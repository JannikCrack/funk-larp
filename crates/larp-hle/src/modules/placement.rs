//! Which of the host's processors the title runs on.
//!
//! The console is uniform: eight cores of one kind with two hardware
//! threads each, seven of them the title's, which are the fourteen
//! processors its masks count. The title places its threads by those
//! numbers with `SetThreadGroupAffinity`, its only placement call (the five
//! recording threads share 8 to 12). On the console that only keeps groups
//! of threads apart; it says nothing about which of a host's cores are the
//! better ones, and a host has kinds: cores with a larger shared cache, or
//! cores of a faster class.
//!
//! `LARP_CORES` says what is done:
//! - `fast`, the default: the threads that run the title are bound to the
//!   host's better cores ([`better`]), with the layer's threads that do a
//!   frame's work beside them, and the title's masks are not passed on: the
//!   host's scheduler spreads those threads over those cores. Every other
//!   thread runs on all the processors the process was started with, so
//!   that compiles and writes do not take processors from the title's
//!   threads while the others idle: the layer's pipeline workers, its
//!   writers and watchers, the emulated console units (storage, XMA), and
//!   the host libraries' threads (the host D3D12's, the card driver's, the
//!   host's thread pool). The process itself is not bound: a thread's mask
//!   must lie inside its process's. A new thread starts with its process's
//!   mask, not its creator's (on Windows; Wine's server does the same), so
//!   each thread is bound by itself, before it runs anything of its own:
//!   - the title's main thread first thing (`spawn_main`'s start, [`title_thread`]);
//!   - every thread a title image creates: the title's `CreateThread` is
//!     this module's, which creates it suspended and binds it ([`CreateThread`]);
//!   - the layer's threads that run title code (the task queues' workers,
//!     delayed deliveries and completions, input callbacks, suspend
//!     routines) as each starts ([`title_thread`]);
//!   - the layer's frame threads as each starts (`larp_gpu::on_frame_thread`).
//!
//!   A mask a title image gives a thread with `SetThreadAffinityMask` (the
//!   video library's, for its own threads: one console processor) is not
//!   passed on either ([`SetThreadAffinityMask`]): it would take the thread
//!   off those cores, or put it on one processor of them.
//!
//!   A thread the card driver starts from the host's own side under Proton
//!   is not a Windows thread: it takes its creator's mask (Linux), which is
//!   all of the process's processors unless a bound thread created it. A host
//!   whose cores are all alike to the process binds nothing.
//! - `title`: the process is not bound, and a mask of console processors is
//!   translated: each console processor is one host core, taken in the
//!   host's order, and the thread may run on every hardware thread of the
//!   cores its mask names. (The call as it was put the five recording
//!   threads on two cores and a half on Windows, which numbers a core's two
//!   hardware threads next to each other: the other hardware thread of a
//!   recording thread's core busy for 76 to 84% of its running time, kernel
//!   traces.) A host that cannot give each console processor
//!   a core of its own gets no placement.
//! - `hybrid`: for hybrid CPUs whose fastest core class has fewer hardware
//!   threads than the console's 14 processors (such as Intel Core Ultra 7
//!   265KF with 8 P-cores and 12 Skymont E-cores, no SMT). Hard-pinning a
//!   14+ thread title onto 8 logical processors starves recording/job threads;
//!   instead, title and frame threads run unbound across all process cores
//!   with soft P-core ideal-processor hints on the layer's frame threads, while
//!   non-frame background workers (DirectStorage, COM reaper, pipeline blob
//!   writes, stall/watchdog helpers, XMA audio) are pinned to the E-cores so
//!   they never preempt or thrash L2 caches on the P-cores. Default `fast`
//!   automatically promotes to `hybrid` on such topologies; `fast-strict`
//!   forces hard pinning.
//! - `free`: nothing is bound and no mask is passed on.
#![allow(non_snake_case)]
// Title code calls this through its import table, passing pointers the real
// API would trust.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::c_void;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock};

use crate::modules::files::host;
use crate::{HleModule, hle_export};

/// `GROUP_AFFINITY`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GroupAffinity {
    mask: usize,
    group: u16,
    reserved: [u16; 3],
}

/// Processors the console gives a title, numbered from 0.
const CONSOLE_PROCESSORS: usize = 14;

/// Why the host has no core for each console processor.
#[derive(Clone, Copy)]
enum NoCores {
    /// The host would not describe its cores.
    NotTold,
    /// Its processors are in more than one group: a thread's mask names
    /// processors of one group only.
    Groups,
    /// It has this many cores of its fastest kind, fewer than the console
    /// has processors.
    Few(usize),
}

/// The host's cores of its fastest kind in the host's order, as the mask of
/// each core's processors: the first [`CONSOLE_PROCESSORS`] of them, one
/// for each console processor.
fn cores() -> &'static Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    static CORES: OnceLock<Result<[u64; CONSOLE_PROCESSORS], NoCores>> = OnceLock::new();
    CORES.get_or_init(|| {
        let cores = host_cores();
        match &cores {
            Ok(cores) => tracing::info!(
                "thread placement: a console processor is a host core; console processors 0 to {} are the host's \
                 processors {}",
                CONSOLE_PROCESSORS - 1,
                cores.iter().map(|&core| listed(core)).collect::<Vec<_>>().join(", ")
            ),
            Err(why) => tracing::info!(
                "thread placement: the host has no core for each of the console's {CONSOLE_PROCESSORS} processors \
                 ({}); the title's placement of its threads is not passed on",
                match why {
                    NoCores::NotTold => "it would not describe its cores".to_owned(),
                    NoCores::Groups => "its processors are in more than one group".to_owned(),
                    NoCores::Few(cores) => format!("it has {cores} cores of its fastest kind"),
                }
            ),
        }
        cores
    })
}

/// `RelationProcessorCore`.
const CORE: u32 = 0;
/// `RelationCache`.
const CACHE: u32 = 2;

/// The host's description of itself by `relation`
/// (`GetLogicalProcessorInformationEx`): of each entry, its bytes.
fn described(relation: u32) -> Option<Vec<Vec<u8>>> {
    let describe = host!("kernel32.dll", "GetLogicalProcessorInformationEx": extern "system" fn(u32, *mut u8, *mut u32) -> i32);
    let mut len = 0u32;
    describe(relation, std::ptr::null_mut(), &mut len);
    // (In 8-byte words: the entries hold 8-byte masks.)
    let mut words = vec![0u64; (len as usize).div_ceil(8)];
    if len == 0 || describe(relation, words.as_mut_ptr().cast(), &mut len) == 0 {
        return None;
    }
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).take(len as usize).collect();
    let mut entries = Vec::new();
    let mut at = 0;
    while at + 8 <= bytes.len() {
        let size = word(&bytes, at + 4, 4) as usize;
        if size < 8 || at + size > bytes.len() {
            return None;
        }
        if word(&bytes, at, 4) as u32 == relation {
            entries.push(bytes[at..at + size].to_vec());
        }
        at += size;
    }
    Some(entries)
}

/// The `n` bytes of `bytes` at `at` as a number.
fn word(bytes: &[u8], at: usize, n: usize) -> u64 {
    bytes[at..at + n].iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b))
}

/// The host's cores: of each, its efficiency class and its processors.
fn classed_cores() -> Result<Vec<(u8, u64)>, NoCores> {
    /// A `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` of a core with one group:
    /// relationship and size, flags, efficiency class, 20 reserved bytes,
    /// the group count at 30, the group's mask at 32 and its number at 40.
    const ENTRY: usize = 48;
    let mut found = Vec::new();
    for entry in described(CORE).ok_or(NoCores::NotTold)? {
        if entry.len() < ENTRY {
            return Err(NoCores::NotTold);
        }
        if word(&entry, 30, 2) != 1 || word(&entry, 40, 2) != 0 {
            return Err(NoCores::Groups);
        }
        found.push((entry[9], word(&entry, 32, 8)));
    }
    Ok(found)
}

/// The processors under the largest L3 cache(s), restricted to the fastest core class.
///
/// On symmetric multi-CCD CPUs, equally sized L3 domains would otherwise be
/// unioned and disable `fast` placement. Pick the lowest-numbered domain only
/// when it can provide all console processors; otherwise preserve the union.
fn largest_cache_mask(caches: &[(u64, u64)], fast: u64) -> u64 {
    let largest = caches
        .iter()
        .filter(|(_, mask)| *mask & fast != 0)
        .map(|(size, _)| *size)
        .max();
    let Some(largest) = largest else {
        return 0;
    };
    let mut masks: Vec<u64> = caches
        .iter()
        .filter(|(size, mask)| *size == largest && *mask & fast != 0)
        .map(|(_, mask)| *mask & fast)
        .collect();
    masks.sort_unstable();
    masks.dedup();
    masks.sort_unstable_by_key(|mask| mask.trailing_zeros());
    if masks.len() > 1
        && let Some(mask) = masks
            .iter()
            .copied()
            .find(|mask| mask.count_ones() >= CONSOLE_PROCESSORS as u32)
    {
        return mask;
    }
    masks.into_iter().fold(0, |all, mask| all | mask)
}

/// The host's better cores, as a mask of their processors: of its cores of
/// the fastest class, those under the largest third-level cache where cache
/// sizes differ, or one sufficiently large domain when equal-sized L3 caches
/// span multiple CCDs; otherwise all of that class. `None` where the host
/// does not describe its cores or has several processor groups.
fn better() -> Option<u64> {
    /// A cache's entry: its level at 8, its size at 12, its processors'
    /// mask at 40 and their group at 48.
    const ENTRY: usize = 56;
    let cores = classed_cores().ok()?;
    let fastest = cores.iter().map(|core| core.0).max()?;
    let fast = cores.iter().filter(|core| core.0 == fastest).fold(0, |all, core| all | core.1);
    // (size, the processors under it) of each third-level cache over them.
    let caches: Vec<(u64, u64)> = described(CACHE)
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry.len() >= ENTRY && entry[8] == 3 && word(entry, 48, 2) == 0)
        .map(|entry| (word(entry, 12, 4), word(entry, 40, 8)))
        .filter(|cache| cache.1 & fast != 0)
        .collect();
    let under = largest_cache_mask(&caches, fast);
    Some(if under & fast != 0 { under & fast } else { fast })
}

/// What `LARP_CORES` asks for (the module's text).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Fast,
    FastStrict,
    Hybrid,
    Title,
    Free,
}

/// Resolved placement strategy for this host's CPU topology.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    /// Nothing is bound or hinted (`LARP_CORES=free`, `title`, or uniform CPU).
    Free,
    /// Bind title threads and layer frame threads to `fast` (e.g. X3D CCD or
    /// CPUs with >= 14 logical processors in their fastest class).
    BindFast { fast: usize },
    /// Hybrid topology with fewer fastest-class threads than the console's 14
    /// processors: title and frame threads stay unbound across `allowed` (with
    /// soft P-core ideal-processor hints on layer frame threads), while
    /// background workers are bound to `e_cores`.
    Hybrid {
        p_cores: usize,
        e_cores: usize,
        allowed: usize,
    },
}

/// Pure topology planner, separated for unit testing.
fn select_plan(mode: Mode, better: Option<u64>, allowed: usize) -> Plan {
    if matches!(mode, Mode::Free | Mode::Title) {
        return Plan::Free;
    }
    let Some(better) = better else {
        return Plan::Free;
    };
    let allowed_u64 = allowed as u64;
    let p_mask = better & allowed_u64;
    if p_mask == 0 || p_mask == allowed_u64 {
        return Plan::Free;
    }
    let e_mask = allowed_u64 & !p_mask;
    let p_cores = p_mask as usize;
    let e_cores = e_mask as usize;
    match mode {
        Mode::FastStrict => Plan::BindFast { fast: p_cores },
        Mode::Hybrid => Plan::Hybrid { p_cores, e_cores, allowed },
        Mode::Fast => {
            if (p_mask.count_ones() as usize) < CONSOLE_PROCESSORS && e_mask != 0 {
                Plan::Hybrid { p_cores, e_cores, allowed }
            } else {
                Plan::BindFast { fast: p_cores }
            }
        }
        Mode::Title | Mode::Free => Plan::Free,
    }
}

/// Returns the 0-based bit index of the `n`-th (mod popcount) set bit in `mask`.
fn nth_set_bit(mask: usize, n: u64) -> Option<u32> {
    let count = u64::from(mask.count_ones());
    if count == 0 {
        return None;
    }
    let mut target = (n % count) as u32;
    let mut m = mask as u64;
    while m != 0 {
        let bit = m.trailing_zeros();
        if target == 0 {
            return Some(bit);
        }
        target -= 1;
        m &= m - 1;
    }
    None
}

/// The mode, read when first asked ([`start`]).
fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = match std::env::var("LARP_CORES").as_deref().map(str::trim) {
            Ok("title") => Mode::Title,
            Ok("free") => Mode::Free,
            Ok("hybrid") => Mode::Hybrid,
            Ok("fast-strict") => Mode::FastStrict,
            Ok("fast") | Err(_) => Mode::Fast,
            Ok(other) => {
                tracing::warn!(
                    "thread placement: LARP_CORES={other} is none of fast, hybrid, fast-strict, title and free; fast is used"
                );
                Mode::Fast
            }
        };
        if mode == Mode::Free {
            tracing::info!("thread placement: LARP_CORES=free; nothing is bound");
        }
        mode
    })
}

/// Reads the mode and topology plan, and registers placement callbacks for the
/// layer's frame and background threads. Called once, before any title code runs.
pub fn start() {
    match plan() {
        Plan::Free => {}
        Plan::BindFast { .. } => {
            larp_gpu::on_frame_thread(frame_thread);
            #[cfg(feature = "diagnostics")]
            larp_gpu::on_report(report);
        }
        Plan::Hybrid { .. } => {
            larp_gpu::on_frame_thread(frame_thread);
            larp_gpu::on_background_thread(background_thread);
            #[cfg(feature = "diagnostics")]
            larp_gpu::on_report(report);
        }
    }
}

/// Resolved placement plan for this run.
fn plan() -> Plan {
    static PLAN: OnceLock<Plan> = OnceLock::new();
    *PLAN.get_or_init(choose_plan)
}

fn choose_plan() -> Plan {
    let m = mode();
    if matches!(m, Mode::Free | Mode::Title) {
        return Plan::Free;
    }
    let process = host!("kernel32.dll", "GetCurrentProcess": extern "system" fn() -> *mut c_void)();
    let get = host!("kernel32.dll", "GetProcessAffinityMask": extern "system" fn(*mut c_void, *mut usize, *mut usize) -> i32);
    let (mut allowed, mut system) = (0usize, 0usize);
    if get(process, &mut allowed, &mut system) == 0 {
        tracing::warn!("thread placement: the host would not say the process's processors; nothing is bound");
        return Plan::Free;
    }
    let better = better();
    if better.is_none() {
        tracing::info!("thread placement: the host does not describe its cores in one group; nothing is bound");
        return Plan::Free;
    }
    let resolved = select_plan(m, better, allowed);
    match resolved {
        Plan::Free => {
            tracing::info!(
                processors = listed(allowed as u64),
                "thread placement: the host's cores are all alike to the process; nothing is bound"
            );
        }
        Plan::BindFast { fast } => {
            tracing::info!(
                bound = listed(fast as u64),
                free = listed(allowed as u64),
                "thread placement: the title's threads and the layer's frame threads are bound to the host's better cores \
                 as each starts; every other thread (pipeline compiles, the layer's writers, storage and XMA, the host \
                 libraries' threads) runs on all of the process's processors"
            );
        }
        Plan::Hybrid { p_cores, e_cores, allowed } => {
            tracing::info!(
                p_cores = listed(p_cores as u64),
                p_count = p_cores.count_ones(),
                e_cores = listed(e_cores as u64),
                e_count = e_cores.count_ones(),
                all = listed(allowed as u64),
                "thread placement: hybrid mode active ({} faster-class processors < {CONSOLE_PROCESSORS} console \
                 processors): title and frame threads stay unbound across all processors (frame threads hinted to \
                 P-cores), while background workers (DirectStorage, COM reaper, blob writer, stall/watchdog, XMA) \
                 are bound to E-cores",
                p_cores.count_ones()
            );
        }
    }
    resolved
}

/// Whose a placed thread is.
#[derive(Clone, Copy)]
enum Side {
    Title = 0,
    Layer = 1,
    Background = 2,
}

/// Threads placed so far: title, layer frame, background (E-core); and calls
/// the host refused.
static BOUND_THREADS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Round-robin counter for assigning soft P-core ideal processor hints in hybrid mode.
static IDEAL_NEXT: AtomicU64 = AtomicU64::new(0);

/// Binds `thread` to `mask`.
fn bind_mask(thread: *mut c_void, mask: usize, side: Side) {
    let set = host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize);
    if set(thread, mask) == 0 {
        if BOUND_THREADS[3].fetch_add(1, Relaxed) == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "thread placement: the host refused to bind a thread; it runs on all of the process's processors"
            );
        }
        return;
    }
    BOUND_THREADS[side as usize].fetch_add(1, Relaxed);
}

/// Sets a soft P-core ideal processor hint on `thread` for a specific P-core
/// slot without restricting its affinity mask.
fn hint_ideal_slot(thread: *mut c_void, p_cores: usize, slot: u64, side: Side) -> Option<u32> {
    let cpu = nth_set_bit(p_cores, slot)?;
    let set_ideal = host!("kernel32.dll", "SetThreadIdealProcessor": extern "system" fn(*mut c_void, u32) -> u32);
    if set_ideal(thread, cpu) == u32::MAX {
        if BOUND_THREADS[3].fetch_add(1, Relaxed) == 0 {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                cpu,
                "thread placement: SetThreadIdealProcessor refused"
            );
        }
        return None;
    }
    BOUND_THREADS[side as usize].fetch_add(1, Relaxed);
    Some(cpu)
}

/// Sets a soft P-core ideal processor hint on `thread` without restricting its
/// affinity mask (used for latency-sensitive layer frame threads and critical
/// title pipeline threads in hybrid mode).
fn hint_ideal(thread: *mut c_void, p_cores: usize, side: Side) {
    let slot = IDEAL_NEXT.fetch_add(1, Relaxed);
    let _ = hint_ideal_slot(thread, p_cores, slot, side);
}

fn current_thread() -> *mut c_void {
    host!("kernel32.dll", "GetCurrentThread": extern "system" fn() -> *mut c_void)()
}

/// Places the calling thread, one that runs title code, according to the active
/// plan. Called first by such a thread.
pub fn title_thread() {
    if let Plan::BindFast { fast } = plan() {
        bind_mask(current_thread(), fast, Side::Title);
    }
}

/// [`title_thread`] for a thread of the layer's that does a frame's work
/// (`larp_gpu::on_frame_thread`).
fn frame_thread() {
    match plan() {
        Plan::BindFast { fast } => bind_mask(current_thread(), fast, Side::Layer),
        Plan::Hybrid { p_cores, .. } => hint_ideal(current_thread(), p_cores, Side::Layer),
        Plan::Free => {}
    }
}

/// Places a non-frame background worker thread (DirectStorage, COM reaper,
/// blob writer, stall/watchdog, XMA decoder) onto E-cores in hybrid mode so
/// background I/O and cleanup never preempt P-cores.
pub fn background_thread() {
    if let Plan::Hybrid { e_cores, .. } = plan() {
        bind_mask(current_thread(), e_cores, Side::Background);
    }
}

/// Number of efficiency-core logical processors reserved for background workers
/// when hybrid mode is active (`None` otherwise).
pub fn background_core_count() -> Option<usize> {
    match plan() {
        Plan::Hybrid { e_cores, .. } => Some(e_cores.count_ones() as usize),
        Plan::BindFast { .. } | Plan::Free => None,
    }
}

/// The report's line, when threads were placed since the last one.
#[cfg(feature = "diagnostics")]
fn report() {
    static SAID: Mutex<[u64; 4]> = Mutex::new([0; 4]);
    let now: [u64; 4] = std::array::from_fn(|i| BOUND_THREADS[i].load(Relaxed));
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if *said == now {
        return;
    }
    *said = now;
    tracing::debug!(
        "thread placement: placed so far: {} title threads, {} layer frame threads, {} background E-core threads; \
         {} calls refused",
        now[0],
        now[1],
        now[2],
        now[3]
    );
}

/// `CREATE_SUSPENDED`.
const CREATE_SUSPENDED: u32 = 4;

/// A title image's new thread, bound where the title's threads run (in
/// [`Plan::BindFast`]) before it runs: created suspended, bound, then let go
/// unless the title asked for it suspended. In [`Plan::Hybrid`] and
/// [`Plan::Free`], title threads inherit the process's full mask directly.
pub extern "system" fn CreateThread(
    attributes: *const c_void,
    stack: usize,
    start: *const c_void,
    parameter: *mut c_void,
    flags: u32,
    id: *mut u32,
) -> *mut c_void {
    let create = host!("kernel32.dll", "CreateThread": extern "system" fn(*const c_void, usize, *const c_void, *mut c_void, u32, *mut u32) -> *mut c_void);
    let Plan::BindFast { fast } = plan() else {
        return create(attributes, stack, start, parameter, flags, id);
    };
    let thread = create(attributes, stack, start, parameter, flags | CREATE_SUSPENDED, id);
    if thread.is_null() {
        return thread;
    }
    bind_mask(thread, fast, Side::Title);
    if flags & CREATE_SUSPENDED == 0 {
        host!("kernel32.dll", "ResumeThread": extern "system" fn(*mut c_void) -> u32)(thread);
    }
    thread
}

/// A title image's mask for a thread: in [`Plan::BindFast`] and [`Plan::Hybrid`]
/// not passed on (returning the active mask the thread may run on); in other
/// modes the host's call as it is.
pub extern "system" fn SetThreadAffinityMask(thread: *mut c_void, mask: usize) -> usize {
    static SAID: std::sync::Once = std::sync::Once::new();
    match plan() {
        Plan::BindFast { fast: effective } | Plan::Hybrid { allowed: effective, .. } => {
            SAID.call_once(|| {
                tracing::debug!(
                    asked = listed(mask as u64),
                    "thread placement: a title image places a thread with SetThreadAffinityMask; not passed on"
                )
            });
            effective
        }
        Plan::Free => host!("kernel32.dll", "SetThreadAffinityMask": extern "system" fn(*mut c_void, usize) -> usize)(thread, mask),
    }
}

fn host_cores() -> Result<[u64; CONSOLE_PROCESSORS], NoCores> {
    // (efficiency class, the core's processors)
    let found = classed_cores()?;
    // On a host with two kinds of core, the faster kind (the higher class).
    let fastest = found.iter().map(|core| core.0).max().ok_or(NoCores::NotTold)?;
    let mut masks: Vec<u64> = found.iter().filter(|core| core.0 == fastest && core.1 != 0).map(|core| core.1).collect();
    masks.sort_unstable_by_key(|mask| mask.trailing_zeros());
    if masks.len() < CONSOLE_PROCESSORS {
        return Err(NoCores::Few(masks.len()));
    }
    Ok(std::array::from_fn(|k| masks[k]))
}

/// The processors of `mask` as text: "8-12", "0-7, 13".
fn listed(mask: u64) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut n = 0;
    while n < 64 {
        if mask >> n & 1 == 0 {
            n += 1;
            continue;
        }
        let first = n;
        while n < 64 && mask >> n & 1 == 1 {
            n += 1;
        }
        out.push(if n - 1 == first { format!("{first}") } else { format!("{first}-{}", n - 1) });
    }
    out.join(", ")
}

/// What the layer does with a mask the title places a thread with, in
/// [`Mode::Title`].
enum Placed {
    /// A mask of console processors: these host processors.
    Host(u64),
    /// A mask of console processors on a host with no core for each: the
    /// thread is not placed.
    Dropped,
    /// Not console processors (no processor, or one past the console's:
    /// the title's mask of "all", which it makes from the host's own
    /// count): to the host as it is.
    AsItIs,
}

fn placed(mask: u64) -> Placed {
    if mask == 0 || mask >> CONSOLE_PROCESSORS != 0 {
        return Placed::AsItIs;
    }
    match cores() {
        Ok(cores) => Placed::Host(
            (0..CONSOLE_PROCESSORS).filter(|k| mask >> k & 1 == 1).fold(0, |host, k| host | cores[k]),
        ),
        Err(_) => Placed::Dropped,
    }
}

/// Whether a console affinity mask represents a focused, latency-critical title
/// thread (1-2 dedicated console cores, outside the 5-core recording pool 8-12)
/// that benefits from a soft P-core ideal-processor hint in hybrid mode.
fn hybrid_focused_slot(mask: u64) -> Option<u64> {
    if mask == 0 || (mask >> CONSOLE_PROCESSORS) != 0 {
        return None;
    }
    // Console processors 8..=12 are the recording worker pool; wide masks (>=3 bits)
    // are general job/streaming pools that should stay free across all 20 cores.
    if mask.count_ones() <= 2 && (mask & 0x1F00) == 0 {
        Some(u64::from(mask.trailing_zeros()))
    } else {
        None
    }
}

/// Says each mask of console processors the title places threads with once,
/// with what became of it.
fn said(mask: u64, host: Option<u64>, done: bool) {
    static SAID: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.contains(&mask) {
        return;
    }
    said.push(mask);
    match host {
        Some(host) => tracing::debug!(
            console = listed(mask),
            host = listed(host),
            accepted = done,
            "thread placement: the title places a thread on console processors; it runs on the host's"
        ),
        None => tracing::debug!(console = listed(mask), "thread placement: the title places a thread on console processors; not passed on"),
    }
}

/// Logs each console mask once in hybrid mode along with any soft P-core hint applied.
fn said_hybrid(mask: u64, ideal_cpu: Option<u32>) {
    static SAID: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.contains(&mask) {
        return;
    }
    said.push(mask);
    match ideal_cpu {
        Some(cpu) => tracing::info!(
            console = listed(mask),
            ideal_p_core = cpu,
            "thread placement: hybrid mode gave focused title thread a soft P-core ideal hint"
        ),
        None => tracing::info!(
            console = listed(mask),
            "thread placement: hybrid mode kept title thread pool unbound across all cores"
        ),
    }
}

/// The title's placement of a thread: not passed on, or translated from the
/// console's processors to the host's, by the mode (the module's text).
pub extern "system" fn SetThreadGroupAffinity(
    thread: *mut c_void,
    affinity: *const GroupAffinity,
    previous: *mut GroupAffinity,
) -> i32 {
    let set = host!("kernel32.dll", "SetThreadGroupAffinity": extern "system" fn(*mut c_void, *const GroupAffinity, *mut GroupAffinity) -> i32);
    if affinity.is_null() {
        return set(thread, affinity, previous);
    }
    // SAFETY: the title passes a `GROUP_AFFINITY`.
    let asked = unsafe { affinity.read_unaligned() };
    let placed = if mode() == Mode::Title { placed(asked.mask as u64) } else { Placed::Dropped };
    match placed {
        Placed::AsItIs => set(thread, affinity, previous),
        Placed::Host(mask) => {
            // (The group as the title has it: it reads the thread's own
            // first, and the cores are all of group 0.)
            let host = GroupAffinity { mask: mask as usize, ..asked };
            let done = set(thread, &host, previous);
            said(asked.mask as u64, Some(mask), done != 0);
            done
        }
        Placed::Dropped => {
            let mask_u64 = asked.mask as u64;
            if let Plan::Hybrid { p_cores, .. } = plan() {
                let ideal = hybrid_focused_slot(mask_u64)
                    .and_then(|slot| hint_ideal_slot(thread, p_cores, slot, Side::Title));
                said_hybrid(mask_u64, ideal);
            } else {
                said(mask_u64, None, true);
            }
            if previous.is_null() {
                return 1;
            }
            // What the thread has, as the call would have told it.
            let get = host!("kernel32.dll", "GetThreadGroupAffinity": extern "system" fn(*mut c_void, *mut GroupAffinity) -> i32);
            get(thread, previous)
        }
    }
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "placement",
        dlls: &[
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-processtopology-*",
            "api-ms-win-core-processthreads-*",
        ],
        exports: vec![hle_export!(SetThreadGroupAffinity), hle_export!(SetThreadAffinityMask), hle_export!(CreateThread)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symmetric_l3_domains_choose_one_console_sized_domain() {
        let first = 0xffff;
        let second = 0xffff_0000;
        assert_eq!(
            largest_cache_mask(&[(32, second), (32, first)], first | second),
            first
        );
    }

    #[test]
    fn hybrid_auto_selected_on_arrow_lake_265kf() {
        // Core Ultra 7 265KF: 8 P-cores (0-1, 6-9, 18-19) + 12 E-cores (2-5, 10-17).
        let p_mask: u64 = 0b1100_0000_0011_1100_0011;
        let allowed: usize = 0xF_FFFF;
        assert_eq!(p_mask.count_ones(), 8);
        assert_eq!(
            select_plan(Mode::Fast, Some(p_mask), allowed),
            Plan::Hybrid {
                p_cores: p_mask as usize,
                e_cores: allowed & !(p_mask as usize),
                allowed,
            }
        );
        assert_eq!(
            select_plan(Mode::FastStrict, Some(p_mask), allowed),
            Plan::BindFast { fast: p_mask as usize }
        );
        assert_eq!(select_plan(Mode::Free, Some(p_mask), allowed), Plan::Free);
    }

    #[test]
    fn bind_fast_preserved_on_16_thread_x3d_ccd() {
        // Dual-CCD X3D (16 logical threads on 3D V-Cache CCD, 32 total).
        let p_mask: u64 = 0xFFFF;
        let allowed: usize = 0xFFFF_FFFF;
        assert_eq!(
            select_plan(Mode::Fast, Some(p_mask), allowed),
            Plan::BindFast { fast: 0xFFFF }
        );
        assert_eq!(
            select_plan(Mode::Hybrid, Some(p_mask), allowed),
            Plan::Hybrid { p_cores: 0xFFFF, e_cores: 0xFFFF_0000, allowed }
        );
    }

    #[test]
    fn symmetric_l3_domains_smaller_than_console_keep_the_union() {
        let first = 0x0fff;
        let second = 0x0fff_0000;
        assert_eq!(
            largest_cache_mask(&[(32, first), (32, second)], first | second),
            first | second
        );
    }

    #[test]
    fn symmetric_l3_tie_uses_the_exact_console_processor_threshold() {
        let fourteen = (1u64 << CONSOLE_PROCESSORS) - 1;
        let second_fourteen = fourteen << 16;
        assert_eq!(
            largest_cache_mask(
                &[(32, second_fourteen), (32, fourteen)],
                fourteen | second_fourteen
            ),
            fourteen
        );

        let thirteen = (1u64 << (CONSOLE_PROCESSORS - 1)) - 1;
        let second_thirteen = thirteen << 16;
        assert_eq!(
            largest_cache_mask(
                &[(32, second_thirteen), (32, thirteen)],
                thirteen | second_thirteen
            ),
            thirteen | second_thirteen
        );
    }

    #[test]
    fn unequal_l3_sizes_keep_the_largest_domain() {
        let first = 0xffff;
        let second = 0xffff_0000;
        assert_eq!(
            largest_cache_mask(&[(32, first), (96, second)], first | second),
            second
        );
    }

    #[test]
    fn a_single_largest_l3_domain_keeps_existing_selection() {
        let larger_cache = 0x0fff;
        let smaller_cache = 0xffff_0000;
        assert_eq!(
            largest_cache_mask(
                &[(96, larger_cache), (32, smaller_cache)],
                larger_cache | smaller_cache
            ),
            larger_cache
        );
    }

    #[test]
    fn selected_l3_mask_is_limited_to_the_fastest_class() {
        let first = 0xffff;
        let fastest = 0x00ff;
        assert_eq!(largest_cache_mask(&[(96, first)], fastest), fastest);
    }

    #[test]
    fn no_l3_cache_data_returns_an_empty_mask() {
        assert_eq!(largest_cache_mask(&[], u64::MAX), 0);
    }

    #[test]
    fn uniform_cpu_uses_free() {
        assert_eq!(select_plan(Mode::Fast, Some(0xFFFF), 0xFFFF), Plan::Free);
        assert_eq!(select_plan(Mode::Hybrid, Some(0xFFFF), 0xFFFF), Plan::Free);
    }

    #[test]
    fn nth_set_bit_cycles_p_cores() {
        let p_mask: usize = 0b1100_0000_0011_1100_0011;
        let expected = [0, 1, 6, 7, 8, 9, 18, 19, 0, 1];
        for (i, &cpu) in expected.iter().enumerate() {
            assert_eq!(nth_set_bit(p_mask, i as u64), Some(cpu));
        }
        assert_eq!(nth_set_bit(0, 0), None);
    }

    #[test]
    fn hybrid_focused_slot_picks_only_dedicated_title_cores() {
        // Dedicated 1-core and 2-core console masks (outside recording pool 8-12).
        assert_eq!(hybrid_focused_slot(1 << 0), Some(0));
        assert_eq!(hybrid_focused_slot(1 << 13), Some(13));
        assert_eq!(hybrid_focused_slot((1 << 2) | (1 << 3)), Some(2));
        // Recording pool (8..=12 = 0x1F00) and any subset of it stays unbound.
        assert_eq!(hybrid_focused_slot(0x1F00), None);
        assert_eq!(hybrid_focused_slot(1 << 8), None);
        // Wide worker masks (>= 3 cores) and invalid masks stay unbound.
        assert_eq!(hybrid_focused_slot(0x00FF), None);
        assert_eq!(hybrid_focused_slot(0x3FFF), None);
        assert_eq!(hybrid_focused_slot(0), None);
        assert_eq!(hybrid_focused_slot(1 << 15), None);
    }
}
