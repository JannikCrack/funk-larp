//! Two-player free-roam co-op client (opt-in: `LARP_COOP=1`).
//!
//! Environment:
//! - `LARP_COOP=1` turns it on (off by default; nothing here runs otherwise).
//! - `LARP_COOP_SERVER=host:port` the relay (`funk-coop-server`), port defaults to 47610.
//! - `LARP_COOP_ROOM=...` / `LARP_COOP_PASS=...` the private room both players join.
//! - `LARP_COOP_NAME=...` optional display name, `LARP_COOP_TP_KEY=0x75` optional
//!   virtual-key for "teleport to friend" (default F6).
//!
//! Split in two halves:
//! - a background UDP thread ([`net_loop`]) that joins the room, sends the local
//!   player's [`State`] at 30 Hz and keeps the latest remote [`State`] in a
//!   `Mutex` snapshot, and
//! - [`tick`], called once per frame on the game's script thread, which spawns,
//!   moves (dead-reckoned + smoothed), and cleans up the friend's ped, vehicle
//!   and blip through the [`CoopGame`] trait. `coop_natives.rs` implements that
//!   trait on top of the real script natives; tests use a fake.

#[path = "coop_protocol.rs"]
#[allow(dead_code)]
pub mod protocol;

use protocol::{Packet, State, FLAG_IN_VEHICLE};
use std::net::{ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A script handle (ped, vehicle or blip) as the natives return it.
pub type Handle = crate::coop_natives::Entity;

/// What the local player looks like this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LocalPlayer {
    pub pos: [f32; 3],
    /// Degrees, the game's heading convention (rotation about +Z).
    pub heading: f32,
    pub vel: [f32; 3],
    pub model_hash: u64,
    /// 0 when on foot.
    pub veh_hash: u64,
    /// -1 = driver, 0.. = passengers, `None` when on foot.
    pub seat: Option<i8>,
    pub aiming: bool,
    pub sprinting: bool,
}

/// The script-thread operations co-op needs. Every method is only ever
/// called from [`tick`] / [`shutdown`] on the script thread.
pub trait CoopGame {
    /// Once per tick before anything else (the real game undoes a lend left by a crash).
    fn housekeeping(&mut self) {}
    fn local_player(&mut self) -> Option<LocalPlayer>;
    /// Get a ped to show the friend as. VI has no synchronous CREATE_PED, so
    /// the real game lends out the other story character's ped.
    fn acquire_ped(&mut self, model: u64, pos: [f32; 3], heading: f32) -> Option<Handle>;
    /// Give a ped from [`Self::acquire_ped`] back (the real game parks it where it was).
    fn release_ped(&mut self, ped: Handle);
    /// `None` while vehicles cannot be spawned (VI: no synchronous create).
    fn spawn_vehicle(&mut self, _model: u64, _pos: [f32; 3], _heading: f32) -> Option<Handle> {
        None
    }
    fn put_ped_in_vehicle(&mut self, _ped: Handle, _veh: Handle, _seat: i8) {}
    fn delete_vehicle(&mut self, _veh: Handle) {}
    /// `heading` in degrees.
    fn set_entity_transform(&mut self, entity: Handle, pos: [f32; 3], heading: f32);
    fn set_entity_velocity(&mut self, _entity: Handle, _vel: [f32; 3]) {}
    fn entity_exists(&mut self, entity: Handle) -> bool;
    fn add_blip_for_entity(&mut self, _entity: Handle) -> Option<Handle> {
        None
    }
    fn remove_blip(&mut self, _blip: Handle) {}
    fn teleport_local(&mut self, pos: [f32; 3]);
    /// Whether the key is held now (default: `GetAsyncKeyState`).
    fn key_down(&mut self, vk: u8) -> bool {
        #[cfg(windows)]
        {
            // SAFETY: plain Win32 query, no pointers.
            unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(i32::from(vk)) < 0 }
        }
        #[cfg(not(windows))]
        {
            let _ = vk;
            false
        }
    }
}

// ---------------------------------------------------------------- config

#[derive(Clone, Debug)]
pub struct Config {
    pub server: String,
    pub room: String,
    pub pass: String,
    pub name: String,
    pub tp_key: u8,
}

impl Config {
    /// `None` unless `LARP_COOP=1` and a server is set.
    pub fn from_env() -> Option<Self> {
        if std::env::var("LARP_COOP").ok().as_deref() != Some("1") {
            return None;
        }
        let Some(server) = std::env::var("LARP_COOP_SERVER").ok().filter(|s| !s.is_empty()) else {
            tracing::warn!("coop: LARP_COOP=1 but LARP_COOP_SERVER is not set; co-op stays off");
            return None;
        };
        let server = if server.contains(':') { server } else { format!("{server}:{}", protocol::DEFAULT_PORT) };
        let tp_key = std::env::var("LARP_COOP_TP_KEY")
            .ok()
            .and_then(|s| {
                let s = s.trim();
                match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                    Some(h) => u8::from_str_radix(h, 16).ok(),
                    None => s.parse().ok(),
                }
            })
            .unwrap_or(0x75); // VK_F6
        Some(Self {
            server,
            room: std::env::var("LARP_COOP_ROOM").unwrap_or_else(|_| "default".into()),
            pass: std::env::var("LARP_COOP_PASS").unwrap_or_default(),
            name: std::env::var("LARP_COOP_NAME").unwrap_or_else(|_| "player".into()),
            tp_key,
        })
    }

    fn join_packet(&self) -> Packet {
        let room = blake3::hash(format!("funk-coop-room:{}", self.room).as_bytes());
        let mut room_id = [0u8; 16];
        room_id.copy_from_slice(&room.as_bytes()[..16]);
        let pass = blake3::hash(format!("funk-coop-pass:{}:{}", self.room, self.pass).as_bytes());
        Packet::Join { room_id, password_hash: *pass.as_bytes(), name: protocol::fixed_str(&self.name) }
    }
}

// ---------------------------------------------------------------- network thread

const SEND_INTERVAL: Duration = Duration::from_millis(33); // ~30 Hz
const JOIN_RETRY: Duration = Duration::from_secs(1);
const PING_INTERVAL: Duration = Duration::from_secs(2);
/// Despawn the friend when nothing was heard for this long (server drops at 10 s).
const REMOTE_STALE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Connecting = 0,
    Joined = 1,
    Rejected = 2,
    Stopped = 3,
}

#[derive(Default)]
struct Shared {
    /// Written by the script thread, sent by the net thread.
    local: Mutex<Option<State>>,
    /// Written by the net thread, read by the script thread.
    remote: Mutex<Option<(State, Instant)>>,
    stop: AtomicBool,
    status: AtomicU8,
}

impl Shared {
    fn status(&self) -> Status {
        match self.status.load(Ordering::Relaxed) {
            1 => Status::Joined,
            2 => Status::Rejected,
            3 => Status::Stopped,
            _ => Status::Connecting,
        }
    }
}

fn net_loop(sock: UdpSocket, cfg: Config, shared: Arc<Shared>) {
    let join = cfg.join_packet().encode();
    let mut last_join: Option<Instant> = None;
    let mut last_send = Instant::now() - SEND_INTERVAL;
    let mut last_ping = Instant::now();
    let mut seq: u32 = 0;
    let mut newest_remote_seq: Option<u32> = None;
    let mut buf = [0u8; protocol::MAX_PACKET];

    while !shared.stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        match shared.status() {
            Status::Connecting => {
                if last_join.is_none_or(|t| now.duration_since(t) >= JOIN_RETRY) {
                    let _ = sock.send(&join);
                    last_join = Some(now);
                }
            }
            Status::Joined => {
                if now.duration_since(last_send) >= SEND_INTERVAL {
                    last_send = now;
                    let local = *shared.local.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(mut st) = local {
                        seq = seq.wrapping_add(1);
                        st.seq = seq;
                        let _ = sock.send(&Packet::State(st).encode());
                    }
                }
                if now.duration_since(last_ping) >= PING_INTERVAL {
                    last_ping = now;
                    let _ = sock.send(&Packet::Ping { nonce: u64::from(seq) }.encode());
                }
            }
            Status::Rejected | Status::Stopped => break,
        }

        // Short timeout keeps the send cadence; drain everything that is queued.
        while let Ok(n) = sock.recv(&mut buf) {
            let Some(pkt) = Packet::decode(&buf[..n]) else { continue };
            match pkt {
                Packet::JoinOk { peer_id } => {
                    if shared.status() != Status::Joined {
                        tracing::info!("coop: joined room as peer {peer_id}");
                    }
                    shared.status.store(Status::Joined as u8, Ordering::Relaxed);
                }
                Packet::JoinErr(e) => {
                    tracing::warn!("coop: join rejected: {e:?}");
                    shared.status.store(Status::Rejected as u8, Ordering::Relaxed);
                }
                Packet::State(st) => {
                    // Drop reordered packets (wrapping compare).
                    let newer = newest_remote_seq.is_none_or(|n| st.seq.wrapping_sub(n) as i32 > 0);
                    if newer {
                        newest_remote_seq = Some(st.seq);
                        *shared.remote.lock().unwrap_or_else(|e| e.into_inner()) = Some((st, Instant::now()));
                    }
                }
                Packet::PeerLeft { .. } => {
                    tracing::info!("coop: friend left");
                    newest_remote_seq = None;
                    *shared.remote.lock().unwrap_or_else(|e| e.into_inner()) = None;
                }
                Packet::Ping { nonce } => {
                    let _ = sock.send(&Packet::Pong { nonce }.encode());
                }
                Packet::Chat { text } => tracing::info!("coop chat: {}", protocol::str_from_fixed(&text)),
                Packet::Pong { .. } | Packet::Join { .. } | Packet::Leave => {}
            }
            if shared.stop.load(Ordering::Relaxed) {
                break;
            }
        }
    }
    let _ = sock.send(&Packet::Leave.encode());
    if shared.status() != Status::Rejected {
        shared.status.store(Status::Stopped as u8, Ordering::Relaxed);
    }
}

/// The running client: net thread + the friend's entities.
pub struct Coop {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    tp_key: u8,
    tp_held: bool,
    last_tick: Option<Instant>,
    remote: RemoteEntities,
}

impl Coop {
    pub fn start(cfg: Config) -> std::io::Result<Self> {
        let addr = cfg
            .server
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "server address"))?;
        let bind = if addr.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" };
        let sock = UdpSocket::bind(bind)?;
        sock.connect(addr)?;
        sock.set_read_timeout(Some(Duration::from_millis(5)))?;
        let shared = Arc::new(Shared::default());
        let tp_key = cfg.tp_key;
        tracing::info!("coop: connecting to {addr} room {:?} (teleport key 0x{tp_key:02X})", cfg.room);
        let s2 = shared.clone();
        let thread = std::thread::Builder::new().name("larp-coop-net".into()).spawn(move || net_loop(sock, cfg, s2))?;
        Ok(Self { shared, thread: Some(thread), tp_key, tp_held: false, last_tick: None, remote: RemoteEntities::default() })
    }

    pub fn status(&self) -> Status {
        self.shared.status()
    }

    /// One frame on the script thread.
    pub fn tick<G: CoopGame>(&mut self, game: &mut G) {
        game.housekeeping();
        let now = Instant::now();
        let dt = self.last_tick.map_or(0.0, |t| now.duration_since(t).as_secs_f32()).min(0.25);
        self.last_tick = Some(now);

        if let Some(me) = game.local_player() {
            *self.shared.local.lock().unwrap_or_else(|e| e.into_inner()) = Some(local_state(&me));
        }

        let remote = *self.shared.remote.lock().unwrap_or_else(|e| e.into_inner());
        let remote = remote.filter(|(_, at)| now.duration_since(*at) < REMOTE_STALE);
        match remote {
            Some((st, at)) => self.remote.update(game, &st, now.duration_since(at).as_secs_f32(), dt),
            None => self.remote.despawn(game),
        }

        let held = game.key_down(self.tp_key);
        if held && !self.tp_held {
            match remote {
                Some((st, at)) => {
                    let p = extrapolate(st.pos, st.vel, now.duration_since(at).as_secs_f32());
                    // Land beside the friend, a little above ground to avoid clipping.
                    game.teleport_local([p[0] + 1.5, p[1], p[2] + 0.5]);
                    tracing::info!("coop: teleported to friend");
                }
                None => tracing::info!("coop: teleport pressed but no friend connected"),
            }
        }
        self.tp_held = held;
    }

    /// Despawn everything and stop the net thread (sends `Leave`).
    pub fn shutdown<G: CoopGame>(&mut self, game: &mut G) {
        self.remote.despawn(game);
        self.stop_thread();
    }

    fn stop_thread(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Coop {
    fn drop(&mut self) {
        // Entities can only be removed on the script thread (`shutdown`); this
        // at least tells the server we left.
        self.stop_thread();
    }
}

fn local_state(me: &LocalPlayer) -> State {
    let mut flags = 0u16;
    if me.veh_hash != 0 && me.seat.is_some() {
        flags |= FLAG_IN_VEHICLE;
    }
    if me.aiming {
        flags |= protocol::FLAG_AIMING;
    }
    if me.sprinting {
        flags |= protocol::FLAG_SPRINTING;
    }
    let flags = protocol::flags_with_seat(flags, if me.veh_hash != 0 { me.seat } else { None });
    State {
        seq: 0,
        pos: me.pos,
        rot_quat: quat_from_heading(me.heading),
        vel: me.vel,
        model_hash: me.model_hash,
        veh_hash: if flags & FLAG_IN_VEHICLE != 0 { me.veh_hash } else { 0 },
        flags,
    }
}

// ---------------------------------------------------------------- remote entities

/// Snap instead of gliding when the shown position is this far off (metres).
const SNAP_DISTANCE: f32 = 25.0;
/// Exponential smoothing rate (1/s): ~90 % of the gap closed in ~0.2 s.
const SMOOTH_RATE: f32 = 12.0;
/// Never extrapolate further than this past the last packet.
const MAX_EXTRAPOLATE: f32 = 0.5;

#[derive(Default)]
struct RemoteEntities {
    ped: Option<(Handle, u64)>,
    veh: Option<(Handle, u64, i8)>,
    blip: Option<Handle>,
    shown_pos: [f32; 3],
    shown_heading: f32,
}

impl RemoteEntities {
    fn update<G: CoopGame>(&mut self, game: &mut G, st: &State, age: f32, dt: f32) {
        let target = extrapolate(st.pos, st.vel, age);
        let target_heading = heading_from_quat(st.rot_quat);

        // The ped: (re)spawn when missing, gone, or the character changed.
        let ped_ok = matches!(self.ped, Some((h, m)) if m == st.model_hash && game.entity_exists(h));
        if !ped_ok && st.model_hash != 0 {
            self.despawn(game);
            if let Some(h) = game.acquire_ped(st.model_hash, target, target_heading) {
                self.ped = Some((h, st.model_hash));
                self.blip = game.add_blip_for_entity(h);
                self.shown_pos = target;
                self.shown_heading = target_heading;
            }
        }
        let Some((ped, _)) = self.ped else { return };

        // The vehicle: follow veh_hash/seat.
        let seat = protocol::flags_seat(st.flags);
        let want_veh = (st.flags & FLAG_IN_VEHICLE != 0 && st.veh_hash != 0).then_some((st.veh_hash, seat.unwrap_or(-1)));
        match (self.veh, want_veh) {
            (Some((h, m, s)), Some((wm, ws))) if m == wm && game.entity_exists(h) => {
                if s != ws {
                    game.put_ped_in_vehicle(ped, h, ws);
                    self.veh = Some((h, m, ws));
                }
            }
            (cur, want) => {
                if let Some((h, ..)) = cur {
                    self.veh = None;
                    if game.entity_exists(h) {
                        game.delete_vehicle(h);
                    }
                    // Put the ped back where the friend is now.
                    game.set_entity_transform(ped, target, target_heading);
                    self.shown_pos = target;
                }
                if let Some((wm, ws)) = want
                    && let Some(h) = game.spawn_vehicle(wm, target, target_heading)
                {
                    game.put_ped_in_vehicle(ped, h, ws);
                    self.veh = Some((h, wm, ws));
                    self.shown_pos = target;
                    self.shown_heading = target_heading;
                }
            }
        }

        // Smooth toward the dead-reckoned target.
        self.shown_pos = smooth_pos(self.shown_pos, target, dt);
        self.shown_heading = smooth_heading(self.shown_heading, target_heading, dt);
        let mover = self.veh.map_or(ped, |(h, ..)| h);
        game.set_entity_transform(mover, self.shown_pos, self.shown_heading);
        game.set_entity_velocity(mover, st.vel);
    }

    fn despawn<G: CoopGame>(&mut self, game: &mut G) {
        if let Some(b) = self.blip.take() {
            game.remove_blip(b);
        }
        // Vehicle first so the ped is not left sitting in it.
        if let Some((h, ..)) = self.veh.take()
            && game.entity_exists(h)
        {
            game.delete_vehicle(h);
        }
        if let Some((h, _)) = self.ped.take()
            && game.entity_exists(h)
        {
            game.release_ped(h);
        }
    }
}

// ---------------------------------------------------------------- math

/// Quaternion `[x, y, z, w]` for a yaw of `heading` degrees about +Z.
pub fn quat_from_heading(heading: f32) -> [f32; 4] {
    let half = heading.to_radians() * 0.5;
    [0.0, 0.0, half.sin(), half.cos()]
}

/// Yaw (degrees, 0..360) of a quaternion `[x, y, z, w]`.
pub fn heading_from_quat(q: [f32; 4]) -> f32 {
    let [x, y, z, w] = q;
    let yaw = (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z));
    yaw.to_degrees().rem_euclid(360.0)
}

fn extrapolate(pos: [f32; 3], vel: [f32; 3], age: f32) -> [f32; 3] {
    let t = age.clamp(0.0, MAX_EXTRAPOLATE);
    [pos[0] + vel[0] * t, pos[1] + vel[1] * t, pos[2] + vel[2] * t]
}

fn smooth_factor(dt: f32) -> f32 {
    1.0 - (-SMOOTH_RATE * dt).exp()
}

fn smooth_pos(shown: [f32; 3], target: [f32; 3], dt: f32) -> [f32; 3] {
    let d = [target[0] - shown[0], target[1] - shown[1], target[2] - shown[2]];
    if (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() > SNAP_DISTANCE {
        return target;
    }
    let k = smooth_factor(dt);
    [shown[0] + d[0] * k, shown[1] + d[1] * k, shown[2] + d[2] * k]
}

fn smooth_heading(shown: f32, target: f32, dt: f32) -> f32 {
    let diff = (target - shown + 540.0).rem_euclid(360.0) - 180.0; // shortest way round
    (shown + diff * smooth_factor(dt)).rem_euclid(360.0)
}

// ---------------------------------------------------------------- global entry points

static COOP: Mutex<Option<Coop>> = Mutex::new(None);

/// Start co-op if `LARP_COOP=1`. Safe to call more than once.
pub fn init_from_env() -> bool {
    let mut g = COOP.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_some() {
        return true;
    }
    let Some(cfg) = Config::from_env() else { return false };
    match Coop::start(cfg) {
        Ok(c) => {
            *g = Some(c);
            true
        }
        Err(e) => {
            tracing::warn!("coop: could not start: {e}");
            false
        }
    }
}

/// Per-frame script-thread hook; starts the client on the first call
/// (when `LARP_COOP=1`) and does nothing when co-op is off.
pub fn tick<G: CoopGame>(game: &mut G) {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        init_from_env();
    });
    if let Some(c) = COOP.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        c.tick(game);
    }
}

/// Whether the client is running (the F11 native test stays off then, since
/// both would move the second character).
pub fn active() -> bool {
    COOP.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

// ---------------------------------------------------------------- the real game

/// [`CoopGame`] over `coop_natives` (build 1.0.2.1). The friend is shown as
/// the other story character's ped, moved with SET_ENTITY_COORDS and turned
/// with SET_ENTITY_HEADING, made undamageable while lent, and parked back
/// where it was on release. The lend is written to `coop-lent.txt`, so a
/// crash or a close mid-session is undone on the next co-op launch. Not
/// available (no safe native): spawning vehicles, blips, walk animation.
pub struct NativeGame {
    pub snap: Option<crate::coop_natives::Snapshot>,
}

/// A lent second character: which, where it was parked, and its damage flag.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lent {
    model: u64,
    parked: [f32; 3],
    damageable: bool,
}

impl Lent {
    fn to_line(self) -> String {
        let [x, y, z] = self.parked;
        format!("{:#x} {x} {y} {z} {}\n", self.model, u8::from(self.damageable))
    }
    fn from_line(s: &str) -> Option<Self> {
        let mut it = s.split_whitespace();
        let model = u64::from_str_radix(it.next()?.trim_start_matches("0x"), 16).ok()?;
        let mut f = || it.next()?.parse::<f32>().ok();
        let parked = [f()?, f()?, f()?];
        let damageable = it.next()? == "1";
        parked.iter().all(|v| v.is_finite()).then_some(Self { model, parked, damageable })
    }
}

fn lent_file() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(std::path::Path::new(&base).join("LarpCustom").join("coop-lent.txt"))
}

fn write_lent(l: Option<Lent>) {
    let Some(path) = lent_file() else { return };
    let r = match l {
        Some(l) => std::fs::create_dir_all(path.parent().unwrap_or(&path)).and_then(|()| std::fs::write(&path, l.to_line())),
        None => std::fs::remove_file(&path).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }),
    };
    if let Err(e) = r {
        tracing::warn!("coop: {}: {e}", path.display());
    }
}

/// The ped lent now.
static LENT: Mutex<Option<(Handle, Lent)>> = Mutex::new(None);
/// A lend left over from a session that did not end cleanly (`None` = not read yet).
static STALE: Mutex<Option<Option<Lent>>> = Mutex::new(None);

fn put_back(ped: Handle, l: Lent) {
    use crate::coop_natives as n;
    n::set_coords_no_offset(ped, l.parked);
    n::set_can_be_damaged(ped, l.damageable);
}

impl CoopGame for NativeGame {
    fn housekeeping(&mut self) {
        use crate::coop_natives as n;
        let mut stale = STALE.lock().unwrap_or_else(|e| e.into_inner());
        let rec = *stale.get_or_insert_with(|| {
            let l = lent_file().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| Lent::from_line(&s));
            if let Some(l) = l {
                tracing::info!("coop: last session left the second character out ({l:?}); putting it back");
            }
            l
        });
        let Some(l) = rec else { return };
        if LENT.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            return; // `acquire_ped` took it over
        }
        let ped = n::secondary_player_ped();
        if !ped.is_none() && n::exists(ped) && n::model(ped) == l.model {
            put_back(ped, l);
            *stale = Some(None);
            write_lent(None);
            tracing::info!("coop: second character put back at {:?}", l.parked);
        }
    }

    fn local_player(&mut self) -> Option<LocalPlayer> {
        let s = self.snap?;
        let in_veh = !s.vehicle.is_none() && s.vehicle_model != 0;
        Some(LocalPlayer {
            pos: s.pos,
            // Sent as degrees of whatever unit the title uses; turned back on the
            // other side by `set_entity_transform`, so the value round-trips.
            heading: s.heading.to_degrees(),
            vel: s.vel,
            model_hash: s.model,
            veh_hash: if in_veh { s.vehicle_model } else { 0 },
            // No seat native yet: report driver.
            seat: in_veh.then_some(-1),
            aiming: false,
            sprinting: false,
        })
    }

    fn acquire_ped(&mut self, _model: u64, pos: [f32; 3], heading: f32) -> Option<Handle> {
        use crate::coop_natives as n;
        let ped = n::secondary_player_ped();
        if ped.is_none() || !n::exists(ped) {
            return None;
        }
        let mut lent = LENT.lock().unwrap_or_else(|e| e.into_inner());
        if lent.is_none_or(|(h, _)| h != ped) {
            let model = n::model(ped);
            // A lend left from a crash: its parked spot is the real one.
            let mut stale = STALE.lock().unwrap_or_else(|e| e.into_inner());
            let l = match stale.and_then(|s| s).filter(|s| s.model == model) {
                Some(s) => {
                    *stale = Some(None);
                    s
                }
                None => Lent { model, parked: n::coords(ped), damageable: n::can_be_damaged(ped) },
            };
            write_lent(Some(l));
            n::set_can_be_damaged(ped, false);
            *lent = Some((ped, l));
            tracing::info!("coop: showing friend as second character {ped} ({l:?})");
        }
        n::set_coords(ped, pos);
        n::set_heading(ped, heading.to_radians());
        Some(ped)
    }

    fn release_ped(&mut self, ped: Handle) {
        use crate::coop_natives as n;
        let taken = LENT.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some((h, l)) = taken
            && h == ped
            && n::exists(ped)
        {
            put_back(ped, l);
            write_lent(None);
            tracing::info!("coop: second character parked back at {:?}", l.parked);
        }
    }

    fn set_entity_transform(&mut self, entity: Handle, pos: [f32; 3], heading: f32) {
        crate::coop_natives::set_coords_no_offset(entity, pos);
        crate::coop_natives::set_heading(entity, heading.to_radians());
    }

    fn entity_exists(&mut self, entity: Handle) -> bool {
        crate::coop_natives::exists(entity)
    }

    fn teleport_local(&mut self, pos: [f32; 3]) {
        use crate::coop_natives as n;
        let me = n::player_ped();
        if n::exists(me) {
            n::set_coords(me, pos);
        }
    }
}

/// Call on the script thread before the game exits / the script thread stops.
pub fn shutdown<G: CoopGame>(game: &mut G) {
    if let Some(mut c) = COOP.lock().unwrap_or_else(|e| e.into_inner()).take() {
        c.shutdown(game);
        tracing::info!("coop: shut down");
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct Fake {
        me: Option<LocalPlayer>,
        next: u64,
        alive: HashMap<Handle, (&'static str, u64)>,
        blips: HashSet<Handle>,
        seats: HashMap<Handle, (Handle, i8)>,
        pos: HashMap<Handle, [f32; 3]>,
        teleported: Option<[f32; 3]>,
        key: bool,
    }
    impl Fake {
        fn new_handle(&mut self) -> Handle {
            self.next += 1;
            crate::coop_natives::Entity([self.next, 0])
        }
        fn count(&self, kind: &str) -> usize {
            self.alive.values().filter(|(k, _)| *k == kind).count()
        }
    }
    impl CoopGame for Fake {
        fn local_player(&mut self) -> Option<LocalPlayer> {
            self.me
        }
        fn acquire_ped(&mut self, model: u64, pos: [f32; 3], _: f32) -> Option<Handle> {
            let h = self.new_handle();
            self.alive.insert(h, ("ped", model));
            self.pos.insert(h, pos);
            Some(h)
        }
        fn release_ped(&mut self, e: Handle) {
            assert_eq!(self.alive.remove(&e).map(|a| a.0), Some("ped"), "double release");
        }
        fn spawn_vehicle(&mut self, model: u64, pos: [f32; 3], _: f32) -> Option<Handle> {
            let h = self.new_handle();
            self.alive.insert(h, ("veh", model));
            self.pos.insert(h, pos);
            Some(h)
        }
        fn put_ped_in_vehicle(&mut self, ped: Handle, veh: Handle, seat: i8) {
            self.seats.insert(ped, (veh, seat));
        }
        fn set_entity_transform(&mut self, e: Handle, pos: [f32; 3], _: f32) {
            self.pos.insert(e, pos);
        }
        fn entity_exists(&mut self, e: Handle) -> bool {
            self.alive.contains_key(&e)
        }
        fn delete_vehicle(&mut self, e: Handle) {
            assert_eq!(self.alive.remove(&e).map(|a| a.0), Some("veh"), "double delete");
        }
        fn add_blip_for_entity(&mut self, _: Handle) -> Option<Handle> {
            let h = self.new_handle();
            self.blips.insert(h);
            Some(h)
        }
        fn remove_blip(&mut self, b: Handle) {
            assert!(self.blips.remove(&b));
        }
        fn teleport_local(&mut self, pos: [f32; 3]) {
            self.teleported = Some(pos);
        }
        fn key_down(&mut self, _: u8) -> bool {
            self.key
        }
    }

    fn st(pos: [f32; 3], veh: u64, seat: Option<i8>) -> State {
        let flags = if veh != 0 { FLAG_IN_VEHICLE } else { 0 };
        State {
            seq: 1,
            pos,
            rot_quat: quat_from_heading(90.0),
            vel: [0.0; 3],
            model_hash: 0x1111,
            veh_hash: veh,
            flags: protocol::flags_with_seat(flags, seat),
        }
    }

    #[test]
    fn math() {
        for h in [0.0f32, 45.0, 90.0, 179.0, 270.0, 359.0] {
            assert!((heading_from_quat(quat_from_heading(h)) - h).abs() < 0.01, "{h}");
        }
        // Shortest way round 350 -> 10 goes up through 0.
        let s = smooth_heading(350.0, 10.0, 0.05);
        assert!(s > 350.0 || s < 10.0, "{s}");
        assert_eq!(extrapolate([0.0; 3], [10.0, 0.0, 0.0], 5.0), [5.0, 0.0, 0.0]);
        assert_eq!(smooth_pos([0.0; 3], [100.0, 0.0, 0.0], 0.016), [100.0, 0.0, 0.0]);
        let p = smooth_pos([0.0; 3], [1.0, 0.0, 0.0], 0.016);
        assert!(p[0] > 0.0 && p[0] < 1.0);
    }

    #[test]
    fn lent_record_round_trips() {
        let l = Lent { model: 0xDEAD_BEEF_0123, parked: [-1234.5, 88.25, -3.0], damageable: true };
        assert_eq!(Lent::from_line(&l.to_line()), Some(l));
        assert_eq!(Lent::from_line("garbage"), None);
        assert_eq!(Lent::from_line("0x1 NaN 0 0 1"), None);
    }

    #[test]
    fn local_state_flags() {
        let mut me = LocalPlayer { veh_hash: 0xAB, seat: Some(-1), sprinting: true, ..Default::default() };
        let s = local_state(&me);
        assert_ne!(s.flags & FLAG_IN_VEHICLE, 0);
        assert_eq!(protocol::flags_seat(s.flags), Some(-1));
        assert_eq!(s.veh_hash, 0xAB);
        me.veh_hash = 0;
        let s = local_state(&me);
        assert_eq!((s.flags & FLAG_IN_VEHICLE, s.veh_hash, protocol::flags_seat(s.flags)), (0, 0, None));
    }

    #[test]
    fn remote_lifecycle() {
        let mut g = Fake::default();
        let mut r = RemoteEntities::default();
        r.update(&mut g, &st([1.0, 2.0, 3.0], 0, None), 0.0, 0.016);
        assert_eq!((g.count("ped"), g.count("veh"), g.blips.len()), (1, 0, 1));

        // Gets in a car (driver).
        r.update(&mut g, &st([5.0, 2.0, 3.0], 0xCA2, Some(-1)), 0.0, 0.016);
        assert_eq!(g.count("veh"), 1);
        let (veh, _) = r.veh.map(|(h, m, _)| (h, m)).unwrap();
        assert_eq!(g.seats[&r.ped.unwrap().0], (veh, -1));
        // Moves the vehicle, not the ped.
        r.update(&mut g, &st([6.0, 2.0, 3.0], 0xCA2, Some(-1)), 0.0, 0.016);
        assert!(g.pos[&veh][0] > 5.0);
        // Swaps car model -> old one deleted, new spawned.
        r.update(&mut g, &st([6.0, 2.0, 3.0], 0xCA3, Some(-1)), 0.0, 0.016);
        assert_eq!(g.count("veh"), 1);
        assert!(!g.alive.contains_key(&veh));
        // Gets out.
        r.update(&mut g, &st([6.0, 2.0, 3.0], 0, None), 0.0, 0.016);
        assert_eq!(g.count("veh"), 0);
        // Ped vanished in-game (e.g. culled) -> respawned.
        let ped = r.ped.unwrap().0;
        g.alive.remove(&ped);
        r.update(&mut g, &st([6.0, 2.0, 3.0], 0, None), 0.0, 0.016);
        assert_eq!((g.count("ped"), g.blips.len()), (1, 1));

        r.despawn(&mut g);
        assert!(g.alive.is_empty() && g.blips.is_empty());
    }

    /// A one-socket fake relay: checks Join, answers JoinOk, relays a remote
    /// State, and sees ours arrive; then the client spawns / teleports / cleans up.
    #[test]
    fn net_end_to_end() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let cfg = Config {
            server: server.local_addr().unwrap().to_string(),
            room: "r".into(),
            pass: "p".into(),
            name: "Jason".into(),
            tp_key: 0x75,
        };
        let expected_join = cfg.join_packet();
        let mut coop = Coop::start(cfg).unwrap();
        let mut buf = [0u8; 256];

        let (n, client) = server.recv_from(&mut buf).unwrap();
        assert_eq!(Packet::decode(&buf[..n]), Some(expected_join));
        server.send_to(&Packet::JoinOk { peer_id: 0 }.encode(), client).unwrap();
        let mut remote = st([10.0, 20.0, 30.0], 0, None);
        remote.seq = 5;
        server.send_to(&Packet::State(remote).encode(), client).unwrap();

        let mut g = Fake { me: Some(LocalPlayer { pos: [1.0, 1.0, 1.0], model_hash: 0x2222, ..Default::default() }), ..Default::default() };
        let deadline = Instant::now() + Duration::from_secs(3);
        while g.count("ped") == 0 && Instant::now() < deadline {
            coop.tick(&mut g);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(coop.status(), Status::Joined);
        assert_eq!(g.count("ped"), 1);

        // Our state reaches the server.
        let got_state = loop {
            let (n, _) = server.recv_from(&mut buf).unwrap();
            if let Some(Packet::State(s)) = Packet::decode(&buf[..n]) {
                break s;
            }
        };
        assert_eq!((got_state.pos, got_state.model_hash), ([1.0, 1.0, 1.0], 0x2222));

        // An older (reordered) packet is ignored.
        let mut old = remote;
        old.seq = 4;
        old.pos = [999.0; 3];
        server.send_to(&Packet::State(old).encode(), client).unwrap();
        std::thread::sleep(Duration::from_millis(50));

        // Teleport on key press (edge triggered).
        g.key = true;
        coop.tick(&mut g);
        let tp = g.teleported.take().unwrap();
        assert!((tp[0] - 11.5).abs() < 0.01 && (tp[1] - 20.0).abs() < 0.01);
        coop.tick(&mut g);
        assert!(g.teleported.is_none());

        // Friend leaves -> despawned.
        server.send_to(&Packet::PeerLeft { peer_id: 1 }.encode(), client).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while g.count("ped") > 0 && Instant::now() < deadline {
            coop.tick(&mut g);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(g.alive.is_empty() && g.blips.is_empty());

        // Shutdown sends Leave.
        coop.shutdown(&mut g);
        let saw_leave = (0..200).any(|_| {
            server.recv_from(&mut buf).ok().is_some_and(|(n, _)| Packet::decode(&buf[..n]) == Some(Packet::Leave))
        });
        assert!(saw_leave);
        assert_eq!(coop.status(), Status::Stopped);
    }

    #[test]
    fn rejected_join_stops_thread() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let cfg = Config { server: server.local_addr().unwrap().to_string(), room: "r".into(), pass: "bad".into(), name: "x".into(), tp_key: 0 };
        let coop = Coop::start(cfg).unwrap();
        let mut buf = [0u8; 256];
        let (_, client) = server.recv_from(&mut buf).unwrap();
        server.send_to(&Packet::JoinErr(protocol::JoinError::WrongPassword).encode(), client).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while coop.status() != Status::Rejected && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(coop.status(), Status::Rejected);
    }
}
