//! Direct engine calls co-op uses to create the friend's car for real
//! (build 1.0.2.1 only, `LARP_COOP=1`).
//!
//! Script natives cannot create a car synchronously in VI, so this does what
//! the game's own vehicle population does: request the model, fill a
//! `VehicleCreateParams` block like the script vehicle creator, call
//! `CreateVehicleFromParams`, register the car with the world entity manager,
//! then add it to the world and wake its physics once its physics instance is
//! attached. Deletion goes through the game's deferred delete, only for a car
//! no script owns and no story character sits in.
//!
//! Every address, signature and offset here is ported from Z-ROX v1.17.12
//! (`crates/zrox-layout/src/game.rs`, `crates/zrox-rt/src/engine.rs`,
//! GPL-3.0-or-later, the same licence as this repository), which spawns cars
//! this way on the same build. Each function's first bytes are checked at
//! install ([`check`]) and against the exe on disk (an ignored test); data
//! globals are pinned through the instruction that reads them. If anything
//! differs, spawning stays off and co-op borrows a nearby car instead.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::coop_natives::Entity;

/// A function (or a data read) and the bytes expected at its start.
#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub name: &'static str,
    pub rva: usize,
    pub bytes: &'static [u8],
}

macro_rules! sites {
    ($($ident:ident = $rva:literal, [$($b:literal)*];)*) => {
        $(pub const $ident: Site = Site { name: stringify!($ident), rva: $rva, bytes: &[$($b),*] };)*
        pub const ALL: &[Site] = &[$($ident),*];
    };
}

sites! {
    GET_ARCHETYPE_FROM_HASH = 0x000B_F810, [0x56 0x57 0x55 0x53 0x48 0x85 0xc9 0x74 0x4b 0x44 0x8b 0x15 0xb4 0x64 0x61 0x07];
    HAS_MODEL_LOADED = 0x04F1_6110, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x28 0x89 0xcd 0x81 0xe5 0xff 0xff 0x3f 0x00];
    MODEL_REQUEST = 0x007A_0F90, [0x41 0x57 0x41 0x56 0x41 0x55 0x41 0x54 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x38 0x40 0x8a 0xac 0x24 0xb0 0x00 0x00 0x00];
    MODEL_REQUEST_DEFAULTS_READ = 0x03B2_5469, [0x4c 0x8d 0x05 0x7c 0x62 0xfc 0x06];
    MODEL_REQUEST_RELEASE = 0x052D_56F0, [0x56 0x48 0x83 0xec 0x20 0x0f 0xb7 0x01 0xa9 0xff 0x3f 0x00 0x00 0x75 0x06 0x48 0x83 0xc4 0x20 0x5e 0xc3];
    VEH_PARAMS_CTOR = 0x0528_5AB0, [0x56 0x57 0x53 0x48 0x83 0xec 0x30 0xc5 0xf8 0x29 0x74 0x24 0x20 0x31 0xc0];
    CREATE_VEHICLE_FROM_PARAMS = 0x0236_3CB0, [0x56 0x48 0x83 0xec 0x20 0x48 0x89 0xce 0xe8 0xd3 0xff 0xff 0xff 0x84 0xc0 0x74 0x4c];
    WORLD_REGISTER_NEW_ENTITY = 0x00A7_E7E0, [0x56 0x57 0x53 0x48 0x83 0xec 0x20 0x4c 0x89 0xc3 0x48 0x89 0xd7 0x48 0x89 0xce];
    WORLD_MANAGER_READ = 0x00C2_FA70, [0x48 0x8b 0x0d 0xb9 0xb2 0xd7 0x08];
    WORLD_ADD = 0x0509_C0B0, [0x48 0x83 0xec 0x58 0x31 0xc0 0x44 0x88 0x4c 0x24 0x28 0x45 0x31 0xc9 0x66 0xc7 0x44 0x24 0x30 0xff 0xff 0xc7 0x44 0x24];
    WORLD_DEFAULT_LOCATION_READ = 0x0066_E152, [0x8b 0x15 0x98 0x7c 0x4d 0x0a];
    PHYS_WAKE = 0x015A_7A10, [0x48 0x83 0xe1 0xf0 0x48 0x8b 0x49 0x38 0x48 0x85 0xc9 0x74 0x16 0x80 0xb9 0x56 0x01 0x00 0x00 0x02 0x0f 0x84 0x46 0x0d];
    PHYSICS_WORLD_READ = 0x0080_A8EB, [0x48 0x8d 0x15 0xd6 0x97 0x33 0x0a];
    VEHICLE_COUNTER_READ = 0x04AB_8BED, [0x8b 0x05 0x5d 0x2b 0x76 0x05];
    VEH_PARAMS_SUB_DTOR = 0x0528_58A0, [0xe9 0x2b 0x00 0x00 0x00 0xcc];
    VEH_PARAMS_RELEASE = 0x0522_4170, [0x48 0x85 0xc9 0x0f 0x85 0x07 0x00 0x00 0x00 0xc3];
    GAME_FREE = 0x04D9_C130, [0xe9 0x1b 0x00 0x00 0x00 0xcc];
    VEHICLE_DELETE = 0x009E_A7E0, [0x56 0x48 0x83 0xec 0x20 0x48 0x89 0xce 0x8b 0x89 0x9c 0x00 0x00 0x00 0xe8 0x4d 0xbb 0x3c 0x04 0x48 0x85 0xc0 0x74 0x12];
    ENTITY_SCRIPT_OWNER = 0x00B8_2E60, [0x48 0x83 0xec 0x28 0xe8 0x37 0x91 0x2b 0x04 0x8b 0x15 0xcd 0x09 0xf6 0x09 0x48 0x89 0xc1 0xe8 0xb9 0xc5 0x30 0x04 0x48];
    VEHICLE_NONRANDOM_OCCUPANT = 0x002F_AE00, [0x41 0x56 0x56 0x57 0x55 0x53 0x48 0x83 0xec 0x20 0xe8 0x71 0x89 0xbb 0x04 0x31 0xff 0x48 0x85 0xc0 0x74 0x45 0x48 0x8b];
    ENTITY_TO_SCRIPT_HANDLE = 0x002A_6520, [0x41 0x56 0x56 0x57 0x53 0x48 0x83 0xec 0x38 0xc5 0xf8 0x57 0xc0 0x48 0x89 0xd6];
    SCRIPT_HANDLE_TO_ENTITY = 0x0035_0170, [0x56 0x48 0x83 0xec 0x20 0xe8 0x56 0x71 0x0e 0x00 0x48 0x85 0xc0 0x74 0x1e 0x48 0x89 0xc6 0x48 0x8b 0x00 0xba 0x14 0x96];
}

/// Data globals and the site whose RIP-relative operand (its last 4 bytes,
/// ending the instruction) points at them.
pub const GLOBALS: &[(Site, usize)] = &[
    (MODEL_REQUEST_DEFAULTS_READ, 0x0AAE_B6EC),
    (WORLD_MANAGER_READ, 0x099A_AD30),
    (WORLD_DEFAULT_LOCATION_READ, 0x0AB4_5DF0),
    (PHYSICS_WORLD_READ, 0x0AB4_40C8),
    (VEHICLE_COUNTER_READ, 0x0A21_B750),
];
const MODEL_REQUEST_DEFAULTS: usize = 0x0AAE_B6EC;
const WORLD_ENTITY_MANAGER: usize = 0x099A_AD30;
const WORLD_DEFAULT_LOCATION: usize = 0x0AB4_5DF0;
const PHYSICS_WORLD: usize = 0x0AB4_40C8;
const VEHICLE_COUNTER: usize = 0x0A21_B750;

/// Where a read site's RIP-relative operand points.
pub fn rip_target(s: Site) -> usize {
    let n = s.bytes.len();
    let disp = i32::from_le_bytes(s.bytes[n - 4..].try_into().unwrap());
    (s.rva as i64 + n as i64 + i64::from(disp)) as usize
}

mod archetype {
    pub const MODEL_TYPE: usize = 153;
    pub const MODEL_TYPE_MASK: u8 = 7;
    pub const TYPE_VEHICLE: u8 = 5;
    pub const INVALID_MODEL_ID: u32 = 0x3F_FFFF;
}
const ENTITY_PHYSICS_INST: usize = 0x38;
const ENTITY_ID: usize = 0x9C;
/// The flags the script request-model command passes.
const REQUEST_FLAGS_SCRIPT: u8 = 6;
const REQUEST_INDEX_MASK: u16 = 0x3FFF;

/// `VehicleCreateParams`, filled the way the game's script vehicle creator fills it.
mod vp {
    pub const SIZE: usize = 0x800;
    pub const MODEL_ID: usize = 0x630;
    pub const KIND: usize = 0x634;
    pub const KIND_VALUE: u64 = 0x0000_0007_0000_0005;
    pub const ENTITY_TYPE: usize = 0x644;
    pub const ENTITY_TYPE_VALUE: u16 = 6;
    pub const MATRIX: usize = 0x650;
    pub const COUNTER: usize = 0x2D0;
    pub const HAS_VARIATION: usize = 0x129;
    pub enum V {
        U8(u8),
        U16(u16),
        U32(u32),
        F32(f32),
    }
    pub const DEFAULTS: &[(usize, V)] = &[
        (0x730, V::U16(0x10)),
        (0x691, V::U8(1)),
        (0x693, V::U8(0)),
        (0x694, V::U8(0)),
        (0x696, V::U8(1)),
        (0x6E0, V::U8(6)),
        (0x2D8, V::U32(u32::MAX)),
        (0x2DC, V::U32(0)),
        (0x098, V::U32(0)),
        (0x09D, V::U8(0)),
        (0x6C4, V::U8(0)),
        (0x6C6, V::U8(1)),
        (0x120, V::U32(0)),
        (0x0D8, V::U32(0)),
        (0x0DC, V::U32(0)),
        (0x6D6, V::U8(0)),
        (0x6D8, V::F32(0.0)),
        (0x6D7, V::U8(0)),
        (0x695, V::U8(1)),
        (0x277, V::U8(1)),
    ];
    pub const SUB_OBJECT: usize = 0x280;
    pub const SUB_OBJECT_TAG: usize = 0xD0;
    pub const SUB_OBJECT_TAG_VALUE: u64 = 0x16;
    pub const BUFFER_A_TAG: usize = 0x158;
    pub const BUFFER_A_TAG_VALUE: u64 = 0x10;
    pub const BUFFER_A_LEN: usize = 0x144;
    pub const BUFFER_A_CAP: usize = 0x140;
    pub const BUFFER_A: usize = 0x148;
    pub const RESOURCE: usize = 0x130;
    pub const BUFFER_B_LEN: usize = 0xCC;
    pub const BUFFER_B: usize = 0xD0;
}

/// Title base once every site checked out (0 = spawning off).
static BASE: AtomicUsize = AtomicUsize::new(0);

/// Whether the code at `code` (the title's bytes at a site) is what we expect.
pub fn site_matches(code: &[u8], s: Site) -> bool {
    code.len() >= s.bytes.len() && &code[..s.bytes.len()] == s.bytes
}

/// Checks every site in the mapped title at `base`; spawning is on only if all match.
pub fn check(base: usize) {
    for s in ALL {
        // SAFETY: the mapped retail image (`coop_natives::install` checked its hash); a read of its code.
        let code = unsafe { std::slice::from_raw_parts((base + s.rva) as *const u8, s.bytes.len()) };
        if !site_matches(code, *s) {
            tracing::warn!("coop: {} at title+{:#x} differs; real car spawning stays off (nearby cars are borrowed)", s.name, s.rva);
            return;
        }
    }
    BASE.store(base, Ordering::Release);
    tracing::info!("coop: {} engine sites checked, real car spawning on", ALL.len());
}

pub fn available() -> bool {
    BASE.load(Ordering::Acquire) != 0
}

fn addr(rva: usize) -> usize {
    let b = BASE.load(Ordering::Acquire);
    assert!(b != 0, "engine used before check");
    b + rva
}

macro_rules! game_fn {
    ($site:expr, fn($($a:ty),*) $(-> $r:ty)?) => {{
        // SAFETY: `check` verified the function's bytes for this build.
        unsafe { std::mem::transmute::<usize, extern "C" fn($($a),*) $(-> $r)?>(addr($site.rva)) }
    }};
}

unsafe fn rd<T: Copy>(a: usize) -> T {
    // SAFETY: the caller's.
    unsafe { std::ptr::read_unaligned(a as *const T) }
}
unsafe fn wr<T: Copy>(a: usize, v: T) {
    // SAFETY: the caller's.
    unsafe { std::ptr::write_unaligned(a as *mut T, v) }
}

/// A vehicle model's id, if `hash` (the 64-bit model key GET_ENTITY_MODEL gives) is one.
pub fn vehicle_model_id(hash: u64) -> Option<u32> {
    let f = game_fn!(GET_ARCHETYPE_FROM_HASH, fn(u64, *mut u32, u8) -> usize);
    let mut id = archetype::INVALID_MODEL_ID;
    let arch = f(hash, &mut id, 0);
    if arch == 0 || id & archetype::INVALID_MODEL_ID == archetype::INVALID_MODEL_ID {
        return None;
    }
    // SAFETY: the game's archetype for a model it knows.
    let kind = unsafe { rd::<u8>(arch + archetype::MODEL_TYPE) } & archetype::MODEL_TYPE_MASK;
    (kind == archetype::TYPE_VEHICLE).then_some(id)
}

pub fn model_loaded(id: u32) -> bool {
    game_fn!(HAS_MODEL_LOADED, fn(u32) -> u8)(id) != 0
}

/// Asks the streaming system for a model like the script request-model
/// command; the returned word holds it until [`release_request`] (0 = refused).
pub fn request_model(id: u32) -> u16 {
    #[repr(C, align(16))]
    struct Zero16([u8; 16]);
    let f = game_fn!(MODEL_REQUEST, fn(*mut u16, *const u32, usize, *const u32, u8, u8, u8, *const Zero16));
    let mut word = 0u16;
    let zero = 0u32;
    let extra = Zero16([0; 16]);
    f(&mut word, &id, addr(MODEL_REQUEST_DEFAULTS), &zero, REQUEST_FLAGS_SCRIPT, 1, 0, &extra);
    word
}

pub fn release_request(word: u16) {
    if word & REQUEST_INDEX_MASK != 0 {
        let mut w = word;
        game_fn!(MODEL_REQUEST_RELEASE, fn(*mut u16))(&mut w);
    }
}

/// The params block of a created vehicle: the world entity manager keeps a
/// pointer to it for a while, so it lives [`PARAMS_KEEP`] before cleanup.
#[repr(C, align(32))]
pub struct VehicleParams([u8; vp::SIZE]);
pub const PARAMS_KEEP: std::time::Duration = std::time::Duration::from_secs(3);

impl VehicleParams {
    fn addr(&mut self) -> usize {
        self.0.as_mut_ptr() as usize
    }

    /// Releases what the game put in the block, in the order the game's own creator does.
    pub fn cleanup(mut self: Box<Self>) {
        let p = self.addr();
        let sub_dtor = game_fn!(VEH_PARAMS_SUB_DTOR, fn(usize));
        let release = game_fn!(VEH_PARAMS_RELEASE, fn(usize));
        let free = game_fn!(GAME_FREE, fn(usize));
        // SAFETY: our own block, filled in by the game's constructor and creator.
        unsafe {
            let q = p + vp::SUB_OBJECT;
            wr::<u64>(q + vp::SUB_OBJECT_TAG, vp::SUB_OBJECT_TAG_VALUE);
            sub_dtor(q);
            wr::<u64>(p + vp::BUFFER_A_TAG, vp::BUFFER_A_TAG_VALUE);
            wr::<u32>(p + vp::BUFFER_A_LEN, 0);
            let a = rd::<usize>(p + vp::BUFFER_A);
            if a != 0 {
                free(a);
            }
            wr::<u32>(p + vp::BUFFER_A_CAP, 0);
            wr::<u64>(p + vp::BUFFER_A, 0);
            release(rd::<usize>(p + vp::RESOURCE));
            wr::<u32>(p + vp::BUFFER_B_LEN, 0);
            let b = rd::<usize>(p + vp::BUFFER_B);
            if b != 0 {
                free(b);
            }
        }
    }
}

/// Right, forward, up for a heading in radians (as the game builds an upright matrix).
pub fn basis(heading: f32) -> [[f32; 3]; 3] {
    let (s, c) = heading.sin_cos();
    [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0]]
}

/// Creates a vehicle of a loaded model, the way vehicle population does.
/// Returns the `CVehicle*` and the params to clean up after [`PARAMS_KEEP`]
/// (when the world kept a pointer to them). `None` if the game refused.
pub fn create_vehicle(model_id: u32, at: [f32; 3], heading: f32) -> Option<(usize, Option<Box<VehicleParams>>)> {
    let ctor = game_fn!(VEH_PARAMS_CTOR, fn(usize));
    let create = game_fn!(CREATE_VEHICLE_FROM_PARAMS, fn(usize) -> usize);
    let register = game_fn!(WORLD_REGISTER_NEW_ENTITY, fn(usize, usize, usize, i32) -> u8);
    let mut params = Box::new(VehicleParams([0; vp::SIZE]));
    let p = params.addr();
    ctor(p);
    let [r, f, u] = basis(heading);
    // SAFETY: our own block (SIZE covers every offset); the counter is a game global pinned by a checked site.
    unsafe {
        for (off, v) in vp::DEFAULTS {
            match *v {
                vp::V::U8(x) => wr(p + off, x),
                vp::V::U16(x) => wr(p + off, x),
                vp::V::U32(x) => wr(p + off, x),
                vp::V::F32(x) => wr(p + off, x),
            }
        }
        wr::<u32>(p + vp::MODEL_ID, model_id);
        wr::<u64>(p + vp::KIND, vp::KIND_VALUE);
        wr::<u16>(p + vp::ENTITY_TYPE, vp::ENTITY_TYPE_VALUE);
        for (i, row) in [r, f, u, at].into_iter().enumerate() {
            wr::<[f32; 4]>(p + vp::MATRIX + 16 * i, [row[0], row[1], row[2], 0.0]);
        }
        let counter = addr(VEHICLE_COUNTER);
        let c = rd::<u32>(counter).wrapping_add(1);
        wr::<u32>(counter, c);
        wr::<u32>(p + vp::COUNTER, c);
        wr::<u8>(p + vp::HAS_VARIATION, 0);
    }
    let veh = create(p);
    if veh == 0 {
        params.cleanup();
        return None;
    }
    // SAFETY: a game global pinned by a checked site.
    let world = unsafe { rd::<usize>(addr(WORLD_ENTITY_MANAGER)) };
    if world != 0 && register(world, veh, p, -1) != 0 {
        Some((veh, Some(params)))
    } else {
        params.cleanup();
        Some((veh, None))
    }
}

/// Adds a newly registered entity to the world and wakes its physics once the
/// world manager attached its physics instance; `false` = not yet (try on a later tick).
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn add_to_world_and_wake(ent: usize) -> bool {
    // SAFETY: the caller's.
    if unsafe { rd::<usize>(ent + ENTITY_PHYSICS_INST) } == 0 {
        return false;
    }
    // SAFETY: a game global pinned by a checked site.
    let loc = unsafe { rd::<u32>(addr(WORLD_DEFAULT_LOCATION)) };
    game_fn!(WORLD_ADD, fn(usize, u32, u8, u8) -> u64)(ent, loc, 0, 0);
    game_fn!(PHYS_WAKE, fn(usize, usize))(ent, addr(PHYSICS_WORLD));
    true
}

/// The 16-byte handle script natives take for an entity.
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn script_handle(ent: usize) -> Entity {
    let mut h = [0u64; 2];
    game_fn!(ENTITY_TO_SCRIPT_HANDLE, fn(usize, *mut [u64; 2], i32))(ent, &mut h, 2);
    Entity(h)
}

/// The entity behind a script handle, as natives resolve it (0 if stale).
pub fn entity_of(h: Entity) -> usize {
    if h.is_none() {
        return 0;
    }
    game_fn!(SCRIPT_HANDLE_TO_ENTITY, fn(*const [u64; 2]) -> usize)(&h.0)
}

/// Queues a vehicle for deletion if no script owns it and no non-random ped
/// (such as a story character) sits in it. Returns whether it was queued.
///
/// # Safety
/// `veh` must be a live vehicle.
pub unsafe fn delete_vehicle(veh: usize) -> bool {
    // SAFETY: the caller's.
    let id = unsafe { rd::<u32>(veh + ENTITY_ID) };
    if game_fn!(ENTITY_SCRIPT_OWNER, fn(usize) -> usize)(veh) != 0 || game_fn!(VEHICLE_NONRANDOM_OCCUPANT, fn(u32) -> bool)(id) {
        return false;
    }
    game_fn!(VEHICLE_DELETE, fn(usize, u32))(veh, 0);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globals_follow_their_read_sites() {
        for &(s, g) in GLOBALS {
            assert_eq!(rip_target(s), g, "{}", s.name);
        }
        assert_eq!(MODEL_REQUEST_DEFAULTS, GLOBALS[0].1);
    }

    #[test]
    fn basis_is_upright_and_orthonormal() {
        let [r, f, u] = basis(0.7);
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        assert!(dot(r, f).abs() < 1e-6 && dot(r, u).abs() < 1e-6 && (dot(f, f) - 1.0).abs() < 1e-6);
        assert_eq!(basis(0.0)[1], [0.0, 1.0, 0.0]);
    }

    #[test]
    fn sites_are_distinct_and_defaults_fit() {
        for (i, a) in ALL.iter().enumerate() {
            assert!(!a.bytes.is_empty());
            for b in &ALL[i + 1..] {
                assert_ne!(a.rva, b.rva, "{} / {}", a.name, b.name);
            }
        }
        for (off, _) in vp::DEFAULTS {
            assert!(off + 4 <= vp::SIZE);
        }
        const { assert!(vp::MATRIX + 64 <= vp::SIZE) };
    }
}
