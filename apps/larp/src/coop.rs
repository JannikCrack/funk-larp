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
/// A map blip id.
pub type Blip = i32;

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
    /// A vehicle to show the friend's car as (VI cannot create one
    /// synchronously: the real game borrows a nearby car, or the local
    /// player's own when they ride together). `None` = none right now.
    fn spawn_vehicle(&mut self, _model: u64, _pos: [f32; 3], _heading: f32) -> Option<Handle> {
        None
    }
    fn put_ped_in_vehicle(&mut self, _ped: Handle, _veh: Handle, _seat: i8) {}
    /// Let go of a vehicle from [`Self::spawn_vehicle`] (the real game leaves it where it is).
    fn delete_vehicle(&mut self, _veh: Handle) {}
    /// The local player's seat when `veh` is the vehicle the local player is in.
    fn local_seat_in(&mut self, _veh: Handle) -> Option<i8> {
        None
    }
    /// `heading` in degrees.
    fn set_entity_transform(&mut self, entity: Handle, pos: [f32; 3], heading: f32);
    fn set_entity_velocity(&mut self, _entity: Handle, _vel: [f32; 3]) {}
    fn entity_exists(&mut self, entity: Handle) -> bool;
    /// Where the entity is now; `None` = unknown (the ped is then placed every frame).
    fn entity_pos(&mut self, _entity: Handle) -> Option<[f32; 3]> {
        None
    }
    /// Walk (1.0), run (2.0) or sprint (3.0) the ped to `pos` with its own
    /// animation. `false` = not supported (the ped is placed every frame).
    fn walk_to(&mut self, _ped: Handle, _pos: [f32; 3], _move_blend: f32) -> bool {
        false
    }
    fn stop_walking(&mut self, _ped: Handle) {}
    fn add_blip(&mut self, _pos: [f32; 3]) -> Option<Blip> {
        None
    }
    fn move_blip(&mut self, _blip: Blip, _pos: [f32; 3]) {}
    fn remove_blip(&mut self, _blip: Blip) {}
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

/// On foot with walk tasks: place the ped outright when it is this far off.
const WALK_SNAP: f32 = 4.0;
/// Re-issue the walk task at most this often (s).
const WALK_REISSUE: f32 = 0.25;
/// Walk toward where the friend will be this far ahead (s).
const WALK_LEAD: f32 = 0.75;

#[derive(Default)]
struct RemoteEntities {
    ped: Option<(Handle, u64)>,
    /// Vehicle, the friend's model and seat it stands for.
    veh: Option<(Handle, u64, i8)>,
    blip: Option<Blip>,
    shown_pos: [f32; 3],
    shown_heading: f32,
    /// A walk task is running.
    walking: bool,
    walk_cooldown: f32,
}

/// Walk (1), run (2) or sprint (3) for a ground speed in m/s.
fn move_blend(speed: f32) -> f32 {
    if speed < 2.5 {
        1.0
    } else if speed < 5.0 {
        2.0
    } else {
        3.0
    }
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

impl RemoteEntities {
    fn update<G: CoopGame>(&mut self, game: &mut G, st: &State, age: f32, dt: f32) {
        let target = extrapolate(st.pos, st.vel, age);
        let target_heading = heading_from_quat(st.rot_quat);

        // The ped: (re)acquire when missing, gone, or the character changed.
        let ped_ok = matches!(self.ped, Some((h, m)) if m == st.model_hash && game.entity_exists(h));
        if !ped_ok && st.model_hash != 0 {
            self.despawn(game);
            if let Some(h) = game.acquire_ped(st.model_hash, target, target_heading) {
                self.ped = Some((h, st.model_hash));
                self.shown_pos = target;
                self.shown_heading = target_heading;
            }
        }
        let Some((ped, _)) = self.ped else { return };
        if self.blip.is_none() {
            self.blip = game.add_blip(target);
        }

        // The vehicle: follow veh_hash/seat.
        let seat = protocol::flags_seat(st.flags).unwrap_or(-1);
        let want_veh = (st.flags & FLAG_IN_VEHICLE != 0 && st.veh_hash != 0).then_some((st.veh_hash, seat));
        match (self.veh, want_veh) {
            (Some((h, m, s)), Some((wm, ws))) if m == wm && game.entity_exists(h) => {
                if s != ws {
                    let free = free_seat(game, h, ws);
                    game.put_ped_in_vehicle(ped, h, free);
                    self.veh = Some((h, m, ws));
                }
            }
            (cur, want) => {
                if let Some((h, ..)) = cur {
                    self.veh = None;
                    // Out of the car first (the game will not delete a car a story character sits in).
                    game.set_entity_transform(ped, target, target_heading);
                    if game.entity_exists(h) {
                        game.delete_vehicle(h);
                    }
                    self.shown_pos = target;
                    self.walking = false;
                }
                if let Some((wm, ws)) = want
                    && let Some(h) = game.spawn_vehicle(wm, target, target_heading)
                {
                    if self.walking {
                        game.stop_walking(ped);
                        self.walking = false;
                    }
                    let free = free_seat(game, h, ws);
                    game.put_ped_in_vehicle(ped, h, free);
                    self.veh = Some((h, wm, ws));
                    if game.local_seat_in(h).is_none() {
                        self.shown_pos = target;
                        self.shown_heading = target_heading;
                    }
                }
            }
        }

        match self.veh {
            Some((v, ..)) => {
                // Shared car: whoever drives moves it.
                let local = game.local_seat_in(v);
                if local.is_none() || (seat == -1 && local != Some(-1)) {
                    self.glide(game, v, target, target_heading, Some(st.vel), dt);
                } else {
                    self.shown_pos = target;
                }
            }
            None => self.on_foot(game, ped, target, target_heading, st.vel, dt),
        }
        if let Some(b) = self.blip {
            game.move_blip(b, self.shown_pos);
        }
    }

    /// Place `e` every frame, smoothed toward the dead-reckoned target.
    fn glide<G: CoopGame>(&mut self, game: &mut G, e: Handle, target: [f32; 3], heading: f32, vel: Option<[f32; 3]>, dt: f32) {
        self.shown_pos = smooth_pos(self.shown_pos, target, dt);
        self.shown_heading = smooth_heading(self.shown_heading, heading, dt);
        game.set_entity_transform(e, self.shown_pos, self.shown_heading);
        if let Some(vel) = vel {
            game.set_entity_velocity(e, vel);
        }
    }

    /// On foot: let the ped walk/run with its own animation and correct only
    /// drift; fall back to [`Self::glide`] where walking is not available.
    fn on_foot<G: CoopGame>(&mut self, game: &mut G, ped: Handle, target: [f32; 3], heading: f32, vel: [f32; 3], dt: f32) {
        let Some(actual) = game.entity_pos(ped) else {
            return self.glide(game, ped, target, heading, None, dt);
        };
        self.walk_cooldown -= dt;
        let err = dist(actual, target);
        if err > WALK_SNAP {
            if self.walking {
                game.stop_walking(ped);
                self.walking = false;
            }
            game.set_entity_transform(ped, target, heading);
            self.shown_pos = target;
            self.shown_heading = heading;
            return;
        }
        self.shown_pos = actual;
        let speed = (vel[0] * vel[0] + vel[1] * vel[1]).sqrt();
        if speed > 0.4 || err > 0.75 {
            if self.walk_cooldown <= 0.0 || !self.walking {
                let lead = extrapolate(target, vel, WALK_LEAD.min(MAX_EXTRAPOLATE * 2.0));
                if game.walk_to(ped, lead, move_blend(speed)) {
                    self.walking = true;
                    self.walk_cooldown = WALK_REISSUE;
                } else {
                    self.glide(game, ped, target, heading, None, dt);
                }
            }
        } else if self.walking {
            // Stopped: end the walk and face the friend's way.
            game.stop_walking(ped);
            self.walking = false;
            self.shown_heading = heading;
            game.set_entity_transform(ped, actual, heading);
        } else if self.walk_cooldown <= 0.0 {
            // Standing: keep turning to the friend's heading now and then.
            self.walk_cooldown = WALK_REISSUE;
            self.shown_heading = heading;
            game.set_entity_transform(ped, actual, heading);
        }
    }

    fn despawn<G: CoopGame>(&mut self, game: &mut G) {
        if let Some(b) = self.blip.take() {
            game.remove_blip(b);
        }
        self.walking = false;
        // The ped first: parking it takes it out of the car, which the game
        // then lets go of (it keeps a car a story character sits in).
        let veh = self.veh.take();
        if let Some((h, _)) = self.ped.take()
            && game.entity_exists(h)
        {
            game.release_ped(h);
        }
        if let Some((h, ..)) = veh
            && game.entity_exists(h)
        {
            game.delete_vehicle(h);
        }
    }
}

/// The friend's seat, moved to the next one when the local player sits there
/// (both in one car).
fn free_seat<G: CoopGame>(game: &mut G, veh: Handle, seat: i8) -> i8 {
    if game.local_seat_in(veh) == Some(seat) { if seat == -1 { 0 } else { seat + 1 } } else { seat }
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
/// The friend's car is created for real through `coop_engine` (ported from
/// Z-ROX) when its sites check out; otherwise a nearby car is borrowed.
/// Walk/run uses TASK_GO_TO_COORD_ANY_MEANS (`LARP_COOP_ANIM=0` turns it off).
/// `GET_CLOSEST_VEHICLE` search radius (m) and flags (70: the value GTA V's
/// scripts use for "any ordinary vehicle").
const BORROW_RADIUS: f32 = 80.0;
const BORROW_FLAGS: i32 = 70;
/// Blip style keys the game's scripts pass to BLIP_ADD_* (NativeDB hash_args).
const BLIP_STYLE_FRIENDLY: u32 = 0xFAAB_68A9;
const BLIP_STYLE_OBJECTIVE: u32 = 0x1857_A152;
static LAST_BORROW: Mutex<Option<Instant>> = Mutex::new(None);

/// Real car spawning (`coop_engine`): the model being streamed in, params
/// blocks the world still points at, cars waiting for their physics, and the
/// cars we created.
#[derive(Default)]
struct Spawner {
    /// Model key, model id, request word, since.
    request: Option<(u64, u32, u16, Instant)>,
    params: Vec<(Box<crate::coop_engine::VehicleParams>, Instant)>,
    /// `CVehicle*`, its handle, since.
    wake: Vec<(usize, Handle, Instant)>,
    ours: Vec<(Handle, usize)>,
    /// Models that cannot be spawned (unknown, never streamed in, refused): borrowed instead.
    no: Vec<u64>,
}
static SPAWNER: Mutex<Spawner> = Mutex::new(Spawner { request: None, params: Vec::new(), wake: Vec::new(), ours: Vec::new(), no: Vec::new() });
/// Give up streaming a car model after this long and borrow one instead.
const MODEL_WAIT: Duration = Duration::from_secs(8);
/// Stop waiting for a new car's physics instance after this long.
const PHYSICS_WAIT: Duration = Duration::from_secs(5);

enum Spawn {
    Made(Handle),
    /// The model is streaming in: try again next tick.
    Wait,
    /// Not possible: borrow a car.
    No,
}

fn spawn_real_vehicle(model: u64, pos: [f32; 3], heading: f32) -> Spawn {
    use crate::coop_engine as e;
    if !e::available() || model == 0 {
        return Spawn::No;
    }
    let mut sp = SPAWNER.lock().unwrap_or_else(|e| e.into_inner());
    if sp.no.contains(&model) {
        return Spawn::No;
    }
    let Some(id) = e::vehicle_model_id(model) else {
        tracing::info!("coop: {model:#x} is not a vehicle model here; borrowing a car");
        sp.no.push(model);
        return Spawn::No;
    };
    if !e::model_loaded(id) {
        match sp.request {
            Some((m, _, _, since)) if m == model => {
                if since.elapsed() > MODEL_WAIT {
                    tracing::warn!("coop: car model {model:#x} did not stream in; borrowing a car");
                    if let Some((.., w, _)) = sp.request.take() {
                        e::release_request(w);
                    }
                    sp.no.push(model);
                    return Spawn::No;
                }
            }
            _ => {
                if let Some((.., w, _)) = sp.request.take() {
                    e::release_request(w);
                }
                let w = e::request_model(id);
                sp.request = Some((model, id, w, Instant::now()));
            }
        }
        return Spawn::Wait;
    }
    let created = e::create_vehicle(id, pos, heading.to_radians());
    if let Some((m, _, w, _)) = sp.request
        && m == model
    {
        e::release_request(w);
        sp.request = None;
    }
    let Some((ptr, params)) = created else {
        tracing::warn!("coop: the game refused to create car {model:#x}; borrowing one");
        sp.no.push(model);
        return Spawn::No;
    };
    if let Some(p) = params {
        sp.params.push((p, Instant::now()));
    }
    // SAFETY: just created, live.
    let h = unsafe { e::script_handle(ptr) };
    sp.wake.push((ptr, h, Instant::now()));
    sp.ours.push((h, ptr));
    tracing::info!("coop: spawned friend's car {model:#x} as {h}");
    Spawn::Made(h)
}

/// Each tick: free params blocks the world is done with, and add new cars to
/// the world once their physics is attached.
fn service_spawner() {
    use crate::coop_engine as e;
    if !e::available() {
        return;
    }
    let mut sp = SPAWNER.lock().unwrap_or_else(|e| e.into_inner());
    while let Some(i) = sp.params.iter().position(|(_, t)| t.elapsed() >= e::PARAMS_KEEP) {
        let (p, _) = sp.params.swap_remove(i);
        p.cleanup();
    }
    sp.wake.retain(|&(ptr, h, since)| {
        if e::entity_of(h) != ptr {
            return false; // gone
        }
        // SAFETY: the handle still resolves to the car we created, so it is live.
        if unsafe { e::add_to_world_and_wake(ptr) } {
            return false;
        }
        since.elapsed() < PHYSICS_WAIT
    });
    sp.ours.retain(|&(h, ptr)| e::entity_of(h) == ptr);
}

/// `LARP_COOP_ANIM=0` turns walk/run tasks off (the ped is then placed every frame).
fn walk_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_COOP_ANIM").ok().as_deref() != Some("0"))
}

/// The local player's seat in their vehicle: driver (-1) or a passenger (0).
fn local_seat(s: crate::coop_natives::Snapshot) -> i8 {
    if crate::coop_natives::ped_in_seat(s.vehicle, -1) == s.ped { -1 } else { 0 }
}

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
    n::clear_tasks(ped);
    n::set_coords_no_offset(ped, l.parked);
    n::set_can_be_damaged(ped, l.damageable);
}

impl CoopGame for NativeGame {
    fn housekeeping(&mut self) {
        use crate::coop_natives as n;
        service_spawner();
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
            seat: in_veh.then(|| local_seat(s)),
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

    fn entity_pos(&mut self, entity: Handle) -> Option<[f32; 3]> {
        crate::coop_natives::exists(entity).then(|| crate::coop_natives::coords(entity))
    }

    fn walk_to(&mut self, ped: Handle, pos: [f32; 3], move_blend: f32) -> bool {
        if !walk_enabled() {
            return false;
        }
        crate::coop_natives::task_go_to(ped, pos, move_blend);
        true
    }

    fn stop_walking(&mut self, ped: Handle) {
        crate::coop_natives::clear_tasks(ped);
    }

    fn set_entity_velocity(&mut self, entity: Handle, vel: [f32; 3]) {
        // Only called for the car the friend drives, so its physics carries on between packets.
        crate::coop_natives::set_velocity(entity, vel);
    }

    fn spawn_vehicle(&mut self, model: u64, pos: [f32; 3], heading: f32) -> Option<Handle> {
        use crate::coop_natives as n;
        let s = self.snap?;
        // Riding together: the friend sits in the local player's car.
        if !s.vehicle.is_none() && n::exists(s.vehicle) && s.vehicle_model == model && dist(s.pos, pos) < 10.0 {
            return Some(s.vehicle);
        }
        // A real car of the friend's model, when the engine path checked out.
        match spawn_real_vehicle(model, pos, heading) {
            Spawn::Made(h) => return Some(h),
            Spawn::Wait => return None,
            Spawn::No => {}
        }
        // Otherwise borrow a nearby car (at most one search a second).
        let mut last = LAST_BORROW.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return None;
        }
        *last = Some(Instant::now());
        let usable = |v: Handle| !v.is_none() && v != s.vehicle && n::exists(v);
        let found = [(pos, model), (s.pos, model), (pos, 0), (s.pos, 0)]
            .into_iter()
            .map(|(at, m)| n::closest_vehicle(at, BORROW_RADIUS, m, BORROW_FLAGS))
            .find(|&v| usable(v))?;
        n::set_coords(found, pos);
        n::set_heading(found, heading.to_radians());
        tracing::info!(
            "coop: friend's car {model:#x} shown with borrowed car {found} (model {:#x})",
            n::model(found)
        );
        Some(found)
    }

    fn put_ped_in_vehicle(&mut self, ped: Handle, veh: Handle, seat: i8) {
        crate::coop_natives::set_ped_into_vehicle(ped, veh, i32::from(seat));
    }

    fn delete_vehicle(&mut self, veh: Handle) {
        let mut sp = SPAWNER.lock().unwrap_or_else(|e| e.into_inner());
        let Some(i) = sp.ours.iter().position(|&(h, _)| h == veh) else {
            // A borrowed car: leave it where the friend left it.
            tracing::info!("coop: friend left car {veh}");
            return;
        };
        let (_, ptr) = sp.ours.swap_remove(i);
        sp.wake.retain(|&(p, ..)| p != ptr);
        if crate::coop_engine::entity_of(veh) == ptr {
            // SAFETY: the handle still resolves to the car we created, so it is live.
            let gone = unsafe { crate::coop_engine::delete_vehicle(ptr) };
            tracing::info!("coop: friend's spawned car {veh} {}", if gone { "deleted" } else { "kept (the game refused)" });
        }
    }

    fn local_seat_in(&mut self, veh: Handle) -> Option<i8> {
        let s = self.snap?;
        (!veh.is_none() && s.vehicle == veh).then(|| local_seat(s))
    }

    fn add_blip(&mut self, pos: [f32; 3]) -> Option<Blip> {
        use crate::coop_natives as n;
        let b = [BLIP_STYLE_FRIENDLY, BLIP_STYLE_OBJECTIVE].into_iter().find_map(|style| {
            let b = n::blip_add_for_coords(style, pos);
            (b != 0 && n::blip_exists(b)).then_some(b)
        });
        match b {
            Some(b) => tracing::info!("coop: friend blip {b}"),
            None => tracing::warn!("coop: no friend blip (BLIP_ADD_FOR_COORDS gave none)"),
        }
        // Do not retry every frame when it fails: -1 stands for "none".
        Some(b.unwrap_or(-1))
    }

    fn move_blip(&mut self, blip: Blip, pos: [f32; 3]) {
        if blip > 0 {
            crate::coop_natives::set_blip_coords(blip, pos);
        }
    }

    fn remove_blip(&mut self, blip: Blip) {
        if blip > 0 && crate::coop_natives::blip_exists(blip) {
            crate::coop_natives::remove_blip(blip);
        }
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
        blips: HashSet<Blip>,
        /// Walk tasks supported (entity_pos + walk_to), and the last one given.
        walks: bool,
        walk: Option<(Handle, [f32; 3], f32)>,
        stops: u32,
        /// The local player's vehicle and seat.
        local_veh: Option<(Handle, i8)>,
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
        fn add_blip(&mut self, _: [f32; 3]) -> Option<Blip> {
            self.next += 1;
            let b = self.next as Blip;
            self.blips.insert(b);
            Some(b)
        }
        fn entity_pos(&mut self, e: Handle) -> Option<[f32; 3]> {
            if self.walks { self.pos.get(&e).copied() } else { None }
        }
        fn walk_to(&mut self, ped: Handle, pos: [f32; 3], blend: f32) -> bool {
            self.walk = Some((ped, pos, blend));
            self.walks
        }
        fn stop_walking(&mut self, _: Handle) {
            self.stops += 1;
        }
        fn local_seat_in(&mut self, veh: Handle) -> Option<i8> {
            self.local_veh.filter(|(v, _)| *v == veh).map(|(_, s)| s)
        }
        fn remove_blip(&mut self, b: Blip) {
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

    fn moving(pos: [f32; 3], vel: [f32; 3]) -> State {
        State { vel, ..st(pos, 0, None) }
    }

    #[test]
    fn walks_with_tasks_and_corrects_drift() {
        let mut g = Fake { walks: true, ..Default::default() };
        let mut r = RemoteEntities::default();
        r.update(&mut g, &moving([0.0; 3], [0.0; 3]), 0.0, 0.016);
        let ped = r.ped.unwrap().0;
        assert_eq!(g.blips.len(), 1);

        // Running east at 4 m/s: a run task toward a point ahead, not a placement.
        r.update(&mut g, &moving([1.0, 0.0, 0.0], [4.0, 0.0, 0.0]), 0.0, 0.016);
        let (h, to, blend) = g.walk.take().unwrap();
        assert_eq!((h, blend), (ped, 2.0));
        assert!(to[0] > 1.0);
        assert_eq!(g.pos[&ped], [0.0; 3], "the task moves it, not us");
        // Re-issued only after the cooldown.
        r.update(&mut g, &moving([1.1, 0.0, 0.0], [4.0, 0.0, 0.0]), 0.0, 0.016);
        assert!(g.walk.is_none());
        r.update(&mut g, &moving([2.0, 0.0, 0.0], [4.0, 0.0, 0.0]), 0.0, 0.3);
        assert!(g.walk.is_some());

        // Stops: walk ended.
        g.pos.insert(ped, [2.0, 0.0, 0.0]);
        r.update(&mut g, &moving([2.1, 0.0, 0.0], [0.0; 3]), 0.0, 0.3);
        assert_eq!((r.walking, g.stops), (false, 1));

        // Fell far behind (blocked, ragdoll...): placed outright.
        r.update(&mut g, &moving([20.0, 0.0, 0.0], [0.0; 3]), 0.0, 0.3);
        assert_eq!(g.pos[&ped], [20.0, 0.0, 0.0]);
    }

    #[test]
    fn shared_car_is_driven_by_its_driver() {
        let mut g = Fake::default();
        let mut r = RemoteEntities::default();
        r.update(&mut g, &st([0.0; 3], 0, None), 0.0, 0.016);
        let ped = r.ped.unwrap().0;
        // The friend gets in as driver; pretend that car is ours and we drive it.
        r.update(&mut g, &st([0.0; 3], 0xCA2, Some(-1)), 0.0, 0.016);
        let veh = r.veh.unwrap().0;
        g.local_veh = Some((veh, -1));
        g.pos.insert(veh, [50.0, 0.0, 0.0]);
        r.update(&mut g, &st([0.0; 3], 0xCA2, Some(0)), 0.0, 0.016);
        assert_eq!(g.seats[&ped], (veh, 0));
        assert_eq!(g.pos[&veh], [50.0, 0.0, 0.0], "we drive: the friend's packets must not move our car");
        // We move over to a passenger seat and the friend drives: their packets move it.
        g.local_veh = Some((veh, 0));
        r.update(&mut g, &st([60.0, 0.0, 0.0], 0xCA2, Some(-1)), 0.0, 0.016);
        assert_eq!(g.seats[&ped], (veh, -1));
        assert!(g.pos[&veh][0] > 50.0, "moved toward the friend at x=60");
        // A seat clash (both claim seat 0) puts the friend one seat over.
        g.local_veh = Some((veh, 0));
        r.update(&mut g, &st([60.0, 0.0, 0.0], 0xCA2, Some(0)), 0.0, 0.016);
        assert_eq!(g.seats[&ped], (veh, 1));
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
