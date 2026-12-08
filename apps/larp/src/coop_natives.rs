//! Script natives for co-op, called from a per-frame tick on a script
//! thread (opt-in: `LARP_COOP=1`; unset, nothing is placed or called).
//!
//! Build 1.0.2.1 only (`RETAIL_BUILD`, PE stamp 1794606036). What this
//! relies on, all read from that build's code:
//!
//! - The tick: the script manager's per-frame update
//!   `script_mgr_update(group)` at title+0x29DFAF0 (`push rsi; sub rsp, 50h;
//!   mov esi, ecx`). Group 8 runs the script update; we run after it returns,
//!   once per frame, on the first thread that took it.
//! - A native handler is `fn(ctx)` with a 24-byte context
//!   `{ args: *u64, ret: *u64, argc: i32, retc: i32 }`. Each handler takes the
//!   native lock (title+0xAAD44E0) itself. With `argc < 0` it writes its own
//!   64-bit id to `args[0]` (the "discovery" answer, `mov r64, id; mov [rax],
//!   r64`) and then runs anyway, so ids are checked in the code bytes, never by
//!   calling.
//! - Cells are 8 bytes. An entity is a 16-byte reference (two cells), a
//!   vector is 16 bytes (x, y, z, pad: two cells), a model is a 64-bit key.
//!
//! Handler RVAs and ids come from modpapi/scripthook-vi's NativeDB for this
//! build (GPL-3.0-or-later) and were checked against the exe's code. VI has
//! no plain CREATE_PED: creation natives return a script task that needs the
//! VM's own wrappers and a pinned GC handle, and DELETE_* act only on what the
//! calling script owns. So the F11 test moves the second story character's
//! ped (it always exists, parked off-world) instead of spawning one.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::Instant;

const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

/// `script_mgr_update(group)`: its first whole instructions.
const TICK_RVA: usize = 0x029D_FAF0;
const TICK_ENTRY: [u8; 7] = [0x56, 0x48, 0x83, 0xEC, 0x50, 0x89, 0xCE];
/// The group whose update runs the scripts.
const SCRIPT_GROUP: u32 = 8;

/// One native: its handler and the id its discovery answer writes.
#[derive(Clone, Copy, Debug)]
pub struct Native {
    pub name: &'static str,
    pub rva: usize,
    pub id: u64,
}

macro_rules! natives {
    ($($ident:ident = $name:literal, $rva:literal, $id:literal;)*) => {
        $(pub const $ident: Native = Native { name: $name, rva: $rva, id: $id };)*
        pub const ALL: &[Native] = &[$($ident),*];
    };
}

natives! {
    PLAYER_PED_ID = "PLAYER_PED_ID", 0x0450_4480, 0x6471_F11F_F69D_8A77;
    SECONDARY_PLAYER_PED = "VI_GET_SECONDARY_PLAYER_PED", 0x0450_0980, 0xDA47_D31E_9BE2_9968;
    DOES_ENTITY_EXIST = "DOES_ENTITY_EXIST", 0x03C0_7510, 0xD1F0_E988_2BD4_2914;
    GET_ENTITY_COORDS = "GET_ENTITY_COORDS", 0x03C0_9D00, 0x6C66_0BB2_5792_A0F9;
    GET_ENTITY_HEADING = "GET_ENTITY_HEADING", 0x03C0_9ED0, 0x91D0_AAF8_3DCF_226A;
    GET_ENTITY_SPEED = "GET_ENTITY_SPEED", 0x03C0_A900, 0x5ACC_207E_0494_5AEF;
    GET_ENTITY_MODEL = "GET_ENTITY_MODEL", 0x03C0_A460, 0x6DEF_2C9A_2589_560C;
    GET_VEHICLE_PED_IS_USING = "GET_VEHICLE_PED_IS_USING", 0x04BF_5050, 0xE5D1_5782_9F6B_52FE;
    SET_ENTITY_COORDS = "SET_ENTITY_COORDS", 0x03C1_3760, 0xF9F5_FD94_F97B_C258;
    SET_ENTITY_COORDS_NO_OFFSET = "SET_ENTITY_COORDS_NO_OFFSET", 0x03C1_36D0, 0x53E2_5C7A_DC65_CCAE;
    GET_FRAME_COUNT = "GET_FRAME_COUNT", 0x03E8_5700, 0x030E_FF3E_8820_56A7;
    // Co-op friend ped (NativeDB "corroborated", signature fit cost 0).
    SET_ENTITY_HEADING = "SET_ENTITY_HEADING", 0x03C1_3B80, 0xBA3B_9AE4_30D4_63F9;
    GET_ENTITY_CAN_BE_DAMAGED = "GET_ENTITY_CAN_BE_DAMAGED", 0x03C0_9B60, 0x0D0F_FA02_8A20_618C;
    SET_ENTITY_CAN_BE_DAMAGED = "SET_ENTITY_CAN_BE_DAMAGED", 0x03C1_3310, 0x46F1_79E0_F2F9_2ADD;
    // Friend walk/run, car and blip (NativeDB "corroborated"; cells from the
    // game's own call sites; SET_ENTITY_VELOCITY / SET_PED_INTO_VEHICLE also
    // confirmed in game by the DB's authors).
    TASK_GO_TO_COORD_ANY_MEANS = "TASK_GO_TO_COORD_ANY_MEANS", 0x044C_5EF0, 0x8705_C177_A43B_B734;
    CLEAR_PED_TASKS = "CLEAR_PED_TASKS", 0x044B_D630, 0xE950_0D32_1E10_C3ED;
    SET_ENTITY_VELOCITY = "SET_ENTITY_VELOCITY", 0x03C1_4F10, 0x9169_2E90_E366_4484;
    SET_PED_INTO_VEHICLE = "SET_PED_INTO_VEHICLE", 0x04BF_8EA0, 0x61E3_F9C2_08A4_F29D;
    GET_PED_IN_VEHICLE_SEAT = "GET_PED_IN_VEHICLE_SEAT", 0x04A8_5110, 0x8F49_AC99_44BF_22DD;
    GET_CLOSEST_VEHICLE = "GET_CLOSEST_VEHICLE", 0x04A8_24C0, 0xC9BA_E7E4_AD0B_A2FC;
    BLIP_ADD_FOR_COORDS = "BLIP_ADD_FOR_COORDS", 0x044B_BFE0, 0x0969_2FFD_AAB2_62AC;
    SET_BLIP_COORDS = "SET_BLIP_COORDS", 0x044C_28C0, 0x1DC2_B631_B009_8B0A;
    REMOVE_BLIP = "REMOVE_BLIP", 0x044C_2080, 0xB855_5AB5_0D3C_3625;
    DOES_BLIP_EXIST = "DOES_BLIP_EXIST", 0x044B_DB20, 0xBF7F_4C4E_327D_05E8;
}

/// A script's reference to an entity (16 bytes; all zero is none).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Entity(pub [u64; 2]);

impl Entity {
    pub fn is_none(self) -> bool {
        self.0 == [0, 0]
    }
}

impl std::fmt::Display for Entity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:016x}:{:016x}", self.0[0], self.0[1])
    }
}

/// The context a handler reads (`{args, ret, argc, retc}`).
#[repr(C)]
struct Context {
    args: *mut u64,
    ret: *mut u64,
    argc: i32,
    retc: i32,
}
const _: () = assert!(std::mem::size_of::<Context>() == 24);

/// Whether `code` (a handler's first bytes) tests the argument count and
/// answers discovery with `id`: `83 79 10 00` in its first 16 bytes, and
/// `48 B8+r <id>` followed by `48 89` before the end.
fn handler_matches(code: &[u8], id: u64) -> bool {
    let tests_argc = code[..code.len().min(20)].windows(4).any(|w| w == [0x83, 0x79, 0x10, 0x00]);
    let id = id.to_le_bytes();
    let answers = code.windows(13).any(|w| w[0] == 0x48 && (0xB8..=0xBF).contains(&w[1]) && w[2..10] == id && w[10] == 0x48 && w[11] == 0x89);
    tests_argc && answers
}

/// Title base, once everything checked out.
static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIG_TICK: AtomicUsize = AtomicUsize::new(0);
/// The thread that ticks (0 until the first script update).
static TICK_THREAD: AtomicU32 = AtomicU32::new(0);
static IN_TICK: AtomicBool = AtomicBool::new(false);

/// Checks the build and every handler, then detours the script manager
/// update. Call before the title runs; does nothing unless `LARP_COOP=1`.
pub fn install(blake3_hex: &str, base: usize) {
    if std::env::var("LARP_COOP").ok().as_deref() != Some("1") {
        return;
    }
    if blake3_hex != RETAIL_BUILD {
        tracing::warn!("coop: natives are mapped for build 1.0.2.1 only; co-op stays off");
        return;
    }
    for n in ALL {
        // SAFETY: the mapped retail image (its hash); a read of its code.
        let code = unsafe { std::slice::from_raw_parts((base + n.rva) as *const u8, 0x100) };
        if !handler_matches(code, n.id) {
            tracing::warn!("coop: {} at title+{:#x} is not the handler expected (id {:#018x}); co-op stays off", n.name, n.rva, n.id);
            return;
        }
    }
    // SAFETY: the table is for this exact image (its hash), mapped at
    // `base`; the entry is whole instructions with no relative operand; no
    // title thread runs yet.
    match unsafe { larp_loader::detour(base + TICK_RVA, &TICK_ENTRY, &[], tick_hook as *const () as usize, &ORIG_TICK) } {
        Ok(()) => {
            BASE.store(base, Ordering::Release);
            crate::coop_engine::check(base);
            tracing::info!("coop: script tick at title+{TICK_RVA:#x}, {} natives checked (F11: native test)", ALL.len());
        }
        Err(e) => tracing::warn!("coop: script tick at title+{TICK_RVA:#x} not hooked: {e}; co-op stays off"),
    }
}

extern "system" fn tick_hook(group: u32) {
    // SAFETY: `ORIG_TICK` was stored before the detour could run.
    let orig: extern "system" fn(u32) = unsafe { std::mem::transmute(ORIG_TICK.load(Ordering::Acquire)) };
    orig(group);
    if group != SCRIPT_GROUP {
        return;
    }
    // SAFETY: plain Win32 query.
    let me = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    match TICK_THREAD.compare_exchange(0, me, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => tracing::info!("coop: ticking on thread {me}"),
        Err(t) if t != me => return,
        Err(_) => {}
    }
    if IN_TICK.swap(true, Ordering::Acquire) {
        return;
    }
    if std::panic::catch_unwind(on_tick).is_err() {
        tracing::error!("coop: the tick panicked; it stays off");
        BASE.store(0, Ordering::Release);
    }
    IN_TICK.store(false, Ordering::Release);
}

// ---------------------------------------------------------------- invoker

/// Calls `native` with `args` (cells) and returns its first `N` return cells.
/// Only on the tick thread, after `install` checked every handler.
fn call<const N: usize>(native: Native, args: &[u64]) -> [u64; N] {
    let base = BASE.load(Ordering::Acquire);
    assert!(base != 0, "natives used before install");
    let mut cells = [0u64; 16];
    cells[..args.len()].copy_from_slice(args);
    let mut ret = [0u64; 4];
    let mut ctx = Context { args: cells.as_mut_ptr(), ret: ret.as_mut_ptr(), argc: args.len() as i32, retc: N as i32 };
    // SAFETY: a handler checked by `install` for this build, called on the
    // script thread with a context of the layout it reads; `cells` and `ret`
    // hold more than any of the natives above reads or writes.
    unsafe {
        let f: extern "system" fn(*mut Context) = std::mem::transmute(base + native.rva);
        f(&mut ctx);
    }
    let mut out = [0u64; N];
    out.copy_from_slice(&ret[..N]);
    out
}

fn entity_args(e: Entity) -> [u64; 2] {
    e.0
}

fn vec_cells(v: [f32; 3]) -> [u64; 2] {
    let lo = u64::from(v[0].to_bits()) | u64::from(v[1].to_bits()) << 32;
    [lo, u64::from(v[2].to_bits())]
}

fn cells_vec(c: [u64; 2]) -> [f32; 3] {
    [f32::from_bits(c[0] as u32), f32::from_bits((c[0] >> 32) as u32), f32::from_bits(c[1] as u32)]
}

fn f32_cell(c: u64) -> f32 {
    f32::from_bits(c as u32)
}

pub fn player_ped() -> Entity {
    Entity(call::<2>(PLAYER_PED_ID, &[]))
}

/// The other story character's ped (parked off-world while not played).
pub fn secondary_player_ped() -> Entity {
    Entity(call::<2>(SECONDARY_PLAYER_PED, &[]))
}

pub fn exists(e: Entity) -> bool {
    !e.is_none() && call::<1>(DOES_ENTITY_EXIST, &entity_args(e))[0] & 0xFF != 0
}

pub fn coords(e: Entity) -> [f32; 3] {
    let [a, b] = entity_args(e);
    cells_vec(call::<2>(GET_ENTITY_COORDS, &[a, b, 1]))
}

/// Radians, as the title keeps it.
pub fn heading(e: Entity) -> f32 {
    f32_cell(call::<1>(GET_ENTITY_HEADING, &entity_args(e))[0])
}

/// Metres per second.
pub fn speed(e: Entity) -> f32 {
    f32_cell(call::<1>(GET_ENTITY_SPEED, &entity_args(e))[0])
}

/// The 64-bit model key.
pub fn model(e: Entity) -> u64 {
    call::<1>(GET_ENTITY_MODEL, &entity_args(e))[0]
}

/// The vehicle the ped is in or entering (none on foot).
pub fn vehicle_using(e: Entity) -> Entity {
    let [a, b] = entity_args(e);
    Entity(call::<2>(GET_VEHICLE_PED_IS_USING, &[a, b, 0]))
}

/// `SET_ENTITY_COORDS(entity, pos, false, false, false, false, -1.0)`, as
/// the game's scripts call it.
pub fn set_coords(e: Entity, pos: [f32; 3]) {
    let [a, b] = entity_args(e);
    let [x, y] = vec_cells(pos);
    call::<0>(SET_ENTITY_COORDS, &[a, b, x, y, 0, 0, 0, 0, u64::from((-1.0f32).to_bits())]);
}

/// `SET_ENTITY_COORDS_NO_OFFSET(entity, pos, false, false, false, -1.0)`.
pub fn set_coords_no_offset(e: Entity, pos: [f32; 3]) {
    let [a, b] = entity_args(e);
    let [x, y] = vec_cells(pos);
    call::<0>(SET_ENTITY_COORDS_NO_OFFSET, &[a, b, x, y, 0, 0, 0, u64::from((-1.0f32).to_bits())]);
}

/// `SET_ENTITY_HEADING(entity, heading)`, in the unit [`heading`] returns.
pub fn set_heading(e: Entity, heading: f32) {
    let [a, b] = entity_args(e);
    call::<0>(SET_ENTITY_HEADING, &[a, b, u64::from(heading.to_bits())]);
}

pub fn can_be_damaged(e: Entity) -> bool {
    call::<1>(GET_ENTITY_CAN_BE_DAMAGED, &entity_args(e))[0] & 0xFF != 0
}

pub fn set_can_be_damaged(e: Entity, on: bool) {
    let [a, b] = entity_args(e);
    call::<0>(SET_ENTITY_CAN_BE_DAMAGED, &[a, b, u64::from(on)]);
}

/// `TASK_GO_TO_COORD_ANY_MEANS(ped, pos, move_blend, no vehicle, false, 0, -1.0)`:
/// walk (1.0), run (2.0) or sprint (3.0) to `pos` with the ped's own animation.
pub fn task_go_to(ped: Entity, pos: [f32; 3], move_blend: f32) {
    let [a, b] = entity_args(ped);
    let [x, y] = vec_cells(pos);
    call::<0>(TASK_GO_TO_COORD_ANY_MEANS, &[a, b, x, y, u64::from(move_blend.to_bits()), 0, 0, 0, 0, u64::from((-1.0f32).to_bits())]);
}

/// `CLEAR_PED_TASKS(ped, false, false)`.
pub fn clear_tasks(ped: Entity) {
    let [a, b] = entity_args(ped);
    call::<0>(CLEAR_PED_TASKS, &[a, b, 0, 0]);
}

pub fn set_velocity(e: Entity, vel: [f32; 3]) {
    let [a, b] = entity_args(e);
    let [x, y] = vec_cells(vel);
    call::<0>(SET_ENTITY_VELOCITY, &[a, b, x, y]);
}

/// Seat -1 is the driver.
pub fn set_ped_into_vehicle(ped: Entity, veh: Entity, seat: i32) {
    let [a, b] = entity_args(ped);
    let [c, d] = entity_args(veh);
    call::<0>(SET_PED_INTO_VEHICLE, &[a, b, c, d, seat as u32 as u64]);
}

pub fn ped_in_seat(veh: Entity, seat: i32) -> Entity {
    let [a, b] = entity_args(veh);
    Entity(call::<2>(GET_PED_IN_VEHICLE_SEAT, &[a, b, seat as u32 as u64]))
}

/// `GET_CLOSEST_VEHICLE(pos, radius, model, flags)`; model 0 = any.
pub fn closest_vehicle(pos: [f32; 3], radius: f32, model: u64, flags: i32) -> Entity {
    let [x, y] = vec_cells(pos);
    Entity(call::<2>(GET_CLOSEST_VEHICLE, &[x, y, u64::from(radius.to_bits()), model, flags as u32 as u64]))
}

/// `BLIP_ADD_FOR_COORDS(style, pos)`: the blip id (0 = none).
pub fn blip_add_for_coords(style: u32, pos: [f32; 3]) -> i32 {
    let [x, y] = vec_cells(pos);
    call::<1>(BLIP_ADD_FOR_COORDS, &[u64::from(style), x, y])[0] as i32
}

pub fn set_blip_coords(blip: i32, pos: [f32; 3]) {
    let [x, y] = vec_cells(pos);
    call::<1>(SET_BLIP_COORDS, &[blip as u32 as u64, x, y]);
}

pub fn blip_exists(blip: i32) -> bool {
    call::<1>(DOES_BLIP_EXIST, &[blip as u32 as u64])[0] & 0xFF != 0
}

/// `REMOVE_BLIP(&blip)` (it takes the blip by reference and clears it).
pub fn remove_blip(blip: i32) {
    let mut cell = blip as u32 as u64;
    call::<0>(REMOVE_BLIP, &[&raw mut cell as u64]);
}

pub fn frame_count() -> i32 {
    call::<1>(GET_FRAME_COUNT, &[])[0] as i32
}

// ---------------------------------------------------------------- tick and the F11 test

/// The local player as one frame sees it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Snapshot {
    pub ped: Entity,
    pub pos: [f32; 3],
    pub heading: f32,
    /// From the change in position since the last tick.
    pub vel: [f32; 3],
    pub speed: f32,
    pub model: u64,
    pub vehicle: Entity,
    pub vehicle_model: u64,
}

struct TickState {
    last_frame: i32,
    last: Option<(Instant, [f32; 3])>,
    f11_was_down: bool,
    /// The second character's ped and where it was parked, while the test has it out.
    moved: Option<(Entity, [f32; 3])>,
    /// Read the moved ped back this many ticks from now.
    readback_in: u32,
    logged_first: bool,
}

static STATE: Mutex<TickState> = Mutex::new(TickState {
    last_frame: i32::MIN,
    last: None,
    f11_was_down: false,
    moved: None,
    readback_in: 0,
    logged_first: false,
});

/// The latest snapshot (for the co-op client).
pub static LATEST: Mutex<Option<Snapshot>> = Mutex::new(None);

fn velocity(prev: Option<(Instant, [f32; 3])>, now: Instant, pos: [f32; 3]) -> [f32; 3] {
    match prev {
        Some((t, p)) => {
            let dt = now.duration_since(t).as_secs_f32();
            if dt <= 1e-4 || dt > 1.0 {
                return [0.0; 3];
            }
            [(pos[0] - p[0]) / dt, (pos[1] - p[1]) / dt, (pos[2] - p[2]) / dt]
        }
        None => [0.0; 3],
    }
}

/// Three metres in front of `pos` for a heading in radians (+Y at 0,
/// counter-clockwise, as GTA's).
fn ahead(pos: [f32; 3], heading: f32, metres: f32) -> [f32; 3] {
    [pos[0] - heading.sin() * metres, pos[1] + heading.cos() * metres, pos[2]]
}

fn on_tick() {
    if BASE.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let frame = frame_count();
    if frame == s.last_frame {
        return;
    }
    s.last_frame = frame;

    let ped = player_ped();
    if !exists(ped) {
        return;
    }
    let now = Instant::now();
    let pos = coords(ped);
    let vehicle = vehicle_using(ped);
    let snap = Snapshot {
        ped,
        pos,
        heading: heading(ped),
        vel: velocity(s.last, now, pos),
        speed: speed(ped),
        model: model(ped),
        vehicle,
        vehicle_model: if exists(vehicle) { model(vehicle) } else { 0 },
    };
    s.last = Some((now, pos));
    *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(snap);
    if !s.logged_first {
        s.logged_first = true;
        tracing::info!("coop: first tick at frame {frame}: {snap:?}");
    }

    // The co-op client (coop.rs); it owns the second character while it runs.
    crate::coop::tick(&mut crate::coop::NativeGame { snap: Some(snap) });
    if crate::coop::active() && s.moved.is_none() {
        return;
    }

    if s.readback_in > 0 {
        s.readback_in -= 1;
        if s.readback_in == 0 && let Some((other, _)) = s.moved {
            tracing::info!("coop test: second character read back at {:?} (exists {})", coords(other), exists(other));
        }
    }

    // SAFETY: plain Win32 query.
    let down = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(0x7A) } < 0; // VK_F11
    let pressed = down && !s.f11_was_down;
    s.f11_was_down = down;
    if !pressed {
        return;
    }
    tracing::info!("coop test (F11): local {snap:?}");
    match s.moved.take() {
        None => {
            let other = secondary_player_ped();
            if !exists(other) {
                tracing::warn!("coop test: no second story character ped ({other}); nothing moved");
                return;
            }
            let parked = coords(other);
            let to = ahead(pos, snap.heading, 3.0);
            set_coords(other, to);
            tracing::info!("coop test: second character {other} (model {:#018x}) moved from {parked:?} to {to:?}; F11 again parks it", model(other));
            s.moved = Some((other, parked));
            s.readback_in = 30;
        }
        Some((other, parked)) => {
            if exists(other) {
                set_coords_no_offset(other, parked);
                tracing::info!("coop test: second character parked back at {parked:?}, read back {:?}", coords(other));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handler_check_needs_the_argc_test_and_the_id() {
        // GET_FRAME_COUNT as 1.0.2.1 has it (title+0x3E85700).
        let code = [
            0x56, 0x48, 0x83, 0xEC, 0x20, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x14, 0xE8, 0xDD, 0xC7, 0x02,
            0x00, 0x48, 0x8B, 0x4E, 0x08, 0x48, 0x98, 0x48, 0x89, 0x01, 0x48, 0x83, 0xC4, 0x20, 0x5E, 0xC3, 0x48, 0x8B,
            0x06, 0x48, 0xB9, 0xA7, 0x56, 0x20, 0x88, 0x3E, 0xFF, 0x0E, 0x03, 0x48, 0x89, 0x08, 0xEB, 0xDA,
        ];
        assert!(handler_matches(&code, GET_FRAME_COUNT.id));
        assert!(!handler_matches(&code, PLAYER_PED_ID.id));
        let mut no_test = code;
        no_test[5] = 0x90;
        assert!(!handler_matches(&no_test, GET_FRAME_COUNT.id));
    }

    /// Every handler in `ALL` checked against the retail exe on disk, the same
    /// check `install` makes. `LARP_COOP_EXE` overrides the path.
    #[test]
    #[ignore = "needs the retail exe"]
    fn natives_match_retail_exe() {
        let path = std::env::var("LARP_COOP_EXE").unwrap_or_else(|_| r"D:\gta\GAMEFIX\game_scarlett_master.exe".into());
        let exe = std::fs::read(&path).expect("retail exe");
        assert_eq!(blake3::hash(&exe).to_hex().as_str(), RETAIL_BUILD, "not build 1.0.2.1");
        let u16_at = |o: usize| u16::from_le_bytes([exe[o], exe[o + 1]]) as usize;
        let u32_at = |o: usize| u32::from_le_bytes(exe[o..o + 4].try_into().unwrap()) as usize;
        let pe = u32_at(0x3C);
        let (count, opt) = (u16_at(pe + 6), u16_at(pe + 20));
        let file_off = |rva: usize| {
            (0..count).find_map(|i| {
                let s = pe + 24 + opt + i * 40;
                let (va, raw_size, raw) = (u32_at(s + 12), u32_at(s + 16), u32_at(s + 20));
                (rva >= va && rva < va + raw_size).then(|| raw + rva - va)
            })
        };
        for n in ALL {
            let o = file_off(n.rva).unwrap_or_else(|| panic!("{} not in a section", n.name));
            assert!(handler_matches(&exe[o..o + 0x100], n.id), "{} at {:#x} is not id {:#018x}", n.name, n.rva, n.id);
        }
        for s in crate::coop_engine::ALL {
            let o = file_off(s.rva).unwrap_or_else(|| panic!("{} not in a section", s.name));
            assert!(crate::coop_engine::site_matches(&exe[o..], *s), "{} at {:#x} differs", s.name, s.rva);
        }
        let o = file_off(TICK_RVA).unwrap();
        assert_eq!(exe[o..o + TICK_ENTRY.len()], TICK_ENTRY);
    }

    #[test]
    fn natives_are_distinct() {
        for (i, a) in ALL.iter().enumerate() {
            for b in &ALL[i + 1..] {
                assert_ne!(a.rva, b.rva, "{} / {}", a.name, b.name);
                assert_ne!(a.id, b.id, "{} / {}", a.name, b.name);
            }
        }
    }

    #[test]
    fn vectors_round_trip_through_two_cells() {
        let v = [1.5, -2.25, 30.0];
        assert_eq!(cells_vec(vec_cells(v)), v);
    }

    #[test]
    fn velocity_from_two_positions() {
        let t = Instant::now();
        let v = velocity(Some((t, [0.0, 0.0, 0.0])), t + std::time::Duration::from_millis(500), [1.0, 2.0, -1.0]);
        assert!((v[0] - 2.0).abs() < 1e-3 && (v[1] - 4.0).abs() < 1e-3 && (v[2] + 2.0).abs() < 1e-3);
        assert_eq!(velocity(None, t, [1.0; 3]), [0.0; 3]);
    }

    #[test]
    fn ahead_follows_the_heading() {
        let p = ahead([0.0, 0.0, 5.0], 0.0, 3.0);
        assert!(p[0].abs() < 1e-5 && (p[1] - 3.0).abs() < 1e-5 && p[2] == 5.0);
        let p = ahead([0.0, 0.0, 0.0], std::f32::consts::FRAC_PI_2, 3.0);
        assert!((p[0] + 3.0).abs() < 1e-5 && p[1].abs() < 1e-5);
    }
}
