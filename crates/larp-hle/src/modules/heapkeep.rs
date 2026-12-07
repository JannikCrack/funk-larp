//! `LARP_HEAPL_KEEP=1` (off unless set): the title's small-block CPU heap
//! ("heap L") kept mapped. Ported from GIMZZY's larp fork v3.0.0
//! (GPL-3.0-or-later; there a port of the old layer's bounded keep), its
//! `1` mode only (the `report` and `verify` books are left out).
//!
//! What the title does [ATLAS memory-and-frame 11, 49, 95-96; the decompiles
//! of 0x142216940 and 0x140b18dc0]: heap L is one reservation of 64 KiB pages
//! over a pool of physical pages allocated once. An allocation that touches a
//! page with no mapping maps it (`Mem_HeapLMapPage` 0x142216940: under the
//! heap lock a physical page is taken from the title's free list and mapped
//! with `XMemMapPhysicalPages`). Once a frame the main thread's
//! `Frame_KickRenderAndWait` calls `Mem_HeapLReleaseEmptyPages` 0x140b18ce0
//! (the call at 0x1423cf786): every page of the listed regions back to empty
//! is unmapped and its physical page goes back to the free list. Measured on
//! the old layer: about 1,765 unmaps and 1,781 maps a second, 1.0-1.7 ms of
//! job-worker CPU a frame; here each map is a view swap under xmem's lock.
//!
//! With the switch the call at 0x1423cf786 goes through [`site`], which runs
//! the release only when the listed regions reach `LARP_HEAPL_KEEP_REGIONS`
//! (256, at most 480: the title's list holds 512 and its adder has no bound
//! check) or the empty pages reach `LARP_HEAPL_KEEP_MB` (64 MB = 1,024
//! pages); otherwise empty pages stay mapped and the allocator takes them
//! again with no map. Past the budget the title's own release runs whole.
//! The title's own fallback stays: a map that finds the free list empty runs
//! the release itself.
//!
//! Contents: the free list hands out whichever physical page is on top, so a
//! page mapped again already shows another page's old bytes (the title
//! cannot depend on them); a page kept mapped shows what its last user left.
//! No host memory is held beyond today's: heap L's physical pages are
//! committed sections never given back; what is bounded is the free list.
//!
//! A line every 30 s. Must be zero: site calls finding the free list empty,
//! listed regions at 480 or more.
//!
//! Measured on larp-dilih 1.2.2 (PERF-GC-memory, 6 Dec): every site call
//! found the free list empty and no empty page, and the release never ran
//! from the site: the title's map fallback released the pages instead. The
//! keep does nothing useful here as it stands; keep the switch off.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

const PAGE: usize = 64 << 10;

// The title's places, as offsets in its image, and the bytes relied on.
const KICK_SITE: usize = 0x23c_f777;
const KICK_BYTES: [u8; 20] = [
    0x74, 0x12, 0x48, 0x8b, 0x0d, 0x40, 0x15, 0xe4, 0x07, 0x48, 0x8b, 0x01, 0xff, 0x50, 0x38, 0xe8, 0x55, 0x95, 0x74, 0xfe,
];
/// `call Mem_HeapLReleaseEmptyPages` in `Frame_KickRenderAndWait`.
const KICK_CALL: usize = 0x23c_f786;
const KICK_CALL_BYTES: [u8; 5] = [0xe8, 0x55, 0x95, 0x74, 0xfe];
/// `Mem_HeapLReleaseEmptyPages`.
const RELEASE: usize = 0x0b1_8ce0;
/// The release as read (its lock, its list, its region layout, the 0x100 test).
const RELEASE_BYTES: [u8; 189] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x0d, 0xc2, 0xd6, 0x69,
    0x06, 0xe8, 0x45, 0xbe, 0x4e, 0xff, 0x8b, 0x05, 0x1f, 0xe7, 0x69, 0x06, 0x85, 0xc0, 0x75, 0x2a, 0xe8, 0xb6, 0x00, 0x00, 0x00,
    0xc7, 0x05, 0x0c, 0xe7, 0x69, 0x06, 0x00, 0x00, 0x00, 0x00, 0x48, 0x8d, 0x0d, 0x9d, 0xd6, 0x69, 0x06, 0x48, 0x83, 0xc4, 0x20,
    0x5b, 0x5f, 0x5e, 0x41, 0x5c, 0x41, 0x5d, 0x41, 0x5e, 0x41, 0x5f, 0xe9, 0x81, 0x4d, 0x28, 0x04, 0x31, 0xf6, 0x48, 0x8d, 0x3d,
    0xe8, 0xd6, 0x69, 0x06, 0x31, 0xdb, 0x4c, 0x8b, 0x34, 0xdf, 0x49, 0x8b, 0x4e, 0x18, 0x66, 0xf0, 0x81, 0x21, 0xff, 0x7f, 0x41,
    0x8b, 0x4e, 0x08, 0x41, 0x0f, 0xaf, 0x4e, 0x0c, 0x85, 0xc9, 0x74, 0x4e, 0x41, 0x89, 0xcf, 0x45, 0x31, 0xe4, 0x45, 0x31, 0xed,
    0x49, 0x81, 0xc7, 0xff, 0xff, 0x00, 0x00, 0x49, 0xc1, 0xef, 0x10, 0x49, 0x8b, 0x4e, 0x18, 0x66, 0xb8, 0x00, 0x01, 0x66, 0xf0,
    0x42, 0x0f, 0xb1, 0x74, 0x69, 0x02, 0x75, 0x13, 0x49, 0x8b, 0x0e, 0x4c, 0x01, 0xe1, 0xe8, 0xda, 0xdc, 0x6f, 0x01, 0x49, 0x8b,
    0x46, 0x18, 0x66, 0xf0, 0xff, 0x08, 0x49, 0xff, 0xc5, 0x49, 0x81, 0xc4, 0x00, 0x00, 0x01, 0x00, 0x4d, 0x39, 0xef, 0x75, 0xcc,
];
const LOCK: usize = 0x71b_63b8;
const LOCK_ENTER: usize = 0x000_4b40;
const LOCK_LEAVE: usize = 0x4d9_dab0;
const LISTED: usize = 0x71b_6420;
const LISTED_N: usize = 0x71b_7420;
/// Physical pages left on the title's free list (0x142216940 takes one).
const FREE_PAGES: usize = 0x71b_63d8;
/// The arguments of heap L's reservation (0x1422163ad).
const HEAP_KIND: u32 = 0x2040_2000;
const HEAP_FLAGS: u64 = 0x21;
const HEAP_PROTECT: u32 = 4;
/// The title's region list holds 512; at this many listed, a must-be-zero.
const LISTED_DANGER: usize = 480;

/// The title image's base once the site is in place, else 0.
static BASE: AtomicUsize = AtomicUsize::new(0);
static INSTALLED: AtomicBool = AtomicBool::new(false);

fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_HEAPL_KEEP").is_ok_and(|v| v.trim() == "1"))
}

fn number(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

fn budget_pages() -> usize {
    static AT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *AT.get_or_init(|| number("LARP_HEAPL_KEEP_MB", 64).clamp(1, 1 << 16) * (1 << 20) / PAGE)
}

fn regions_limit() -> usize {
    static AT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *AT.get_or_init(|| number("LARP_HEAPL_KEEP_REGIONS", 256).clamp(1, LISTED_DANGER))
}

/// Site calls, releases run, empty pages kept now and at most, and the
/// must-be-zero counts: no free page, listed regions high.
static SITE_CALLS: AtomicU64 = AtomicU64::new(0);
static RUNS: AtomicU64 = AtomicU64::new(0);
static KEPT_NOW: AtomicU64 = AtomicU64::new(0);
static KEPT_MAX: AtomicU64 = AtomicU64::new(0);
static NO_FREE: AtomicU64 = AtomicU64::new(0);
static LISTED_HIGH: AtomicU64 = AtomicU64::new(0);

/// `XMemVirtualAlloc` reserved `[at, at + size)` with these arguments (every
/// successful call). Heap L's reservation, before the frame loop exists, is
/// where the site goes in.
pub(crate) fn reserved(kind: u32, flags: u64, protect: u32) {
    if !on() || kind != HEAP_KIND || flags != HEAP_FLAGS || protect != HEAP_PROTECT {
        return;
    }
    if let Some(base) = crate::runtime::main_image() {
        // SAFETY: the title's main thread is making its heaps: the frame
        // loop that runs the patched call, and the release, run later.
        unsafe { install(base) };
    }
}

/// Puts [`site`] in place of the call at 0x1423cf786.
///
/// # Safety
/// `base` is the mapped title image, and no thread runs those bytes.
unsafe fn install(base: usize) {
    if INSTALLED.swap(true, Relaxed) {
        return;
    }
    let read = |at: usize, n: usize| {
        // SAFETY: inside the mapped image.
        unsafe { std::slice::from_raw_parts((base + at) as *const u8, n) }
    };
    if read(KICK_SITE, KICK_BYTES.len()) != KICK_BYTES || read(RELEASE, RELEASE_BYTES.len()) != RELEASE_BYTES {
        tracing::warn!("heap L keep (LARP_HEAPL_KEEP=1): the bytes at 0x1423cf777 or of the release 0x140b18ce0 differ (another build?); off");
        return;
    }
    BASE.store(base, Relaxed);
    // SAFETY: the caller's promise; the five bytes are compared first.
    if let Err(e) = unsafe { larp_loader::call_site(base + KICK_CALL, &KICK_CALL_BYTES, site as unsafe extern "system" fn() as usize) } {
        BASE.store(0, Relaxed);
        tracing::warn!(error = %e, "heap L keep: the call at 0x1423cf786 not replaced; off");
        return;
    }
    tracing::info!(
        regions = regions_limit(),
        budget_pages = budget_pages(),
        budget_mb = (budget_pages() * PAGE) >> 20,
        "heap L keep (LARP_HEAPL_KEEP=1): the per-frame release runs only at this many listed regions or empty pages; \
         else empty pages stay mapped; a line every 30 s"
    );
    let _ = std::thread::Builder::new().name("larp-heapl-keep".into()).spawn(|| {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(30));
            tracing::info!(
                site_calls = SITE_CALLS.load(Relaxed),
                releases_run = RUNS.load(Relaxed),
                kept_pages = KEPT_NOW.load(Relaxed),
                kept_most = KEPT_MAX.load(Relaxed),
                no_free_page = NO_FREE.load(Relaxed),
                listed_over_480 = LISTED_HIGH.load(Relaxed),
                "heap L keep (LARP_HEAPL_KEEP=1): the last two must be zero"
            );
        }
    });
}

/// The title's heap globals.
fn at(offset: usize) -> usize {
    BASE.load(Relaxed) + offset
}

/// Under the title's heap lock (its own enter and leave, as the release
/// uses them): regions listed and their empty pages (counter word 0x100).
fn count() -> (usize, u64) {
    type Lock = unsafe extern "system" fn(usize);
    // SAFETY: the title's lock functions and data, as the release uses
    // them (its bytes compared at install).
    unsafe {
        let enter: Lock = std::mem::transmute::<usize, Lock>(at(LOCK_ENTER));
        let leave: Lock = std::mem::transmute::<usize, Lock>(at(LOCK_LEAVE));
        enter(at(LOCK));
        let listed = (at(LISTED_N) as *const u32).read_volatile() as usize;
        let mut empty = 0u64;
        for i in 0..listed.min(512) {
            let region = (at(LISTED) as *const usize).add(i).read_volatile() as *const u8;
            if region.is_null() {
                continue;
            }
            let bytes = u64::from(region.add(8).cast::<u32>().read_unaligned()) * u64::from(region.add(0xc).cast::<u32>().read_unaligned());
            let pages = (bytes as usize).div_ceil(PAGE);
            let words = region.add(0x18).cast::<*const u16>().read_unaligned();
            if words.is_null() {
                continue;
            }
            empty += (0..pages).filter(|&p| words.add(1 + p).read_volatile() == 0x100).count() as u64;
        }
        leave(at(LOCK));
        (listed, empty)
    }
}

/// Whether the release runs now: at `listed` regions or `empty` pages.
fn release_due(listed: usize, empty: u64, regions: usize, budget: usize) -> bool {
    listed >= regions || empty as usize >= budget
}

/// In place of `call Mem_HeapLReleaseEmptyPages` at 0x1423cf786 (the main
/// thread, once a frame; no arguments, no result).
unsafe extern "system" fn site() {
    type Release = unsafe extern "system" fn();
    // SAFETY: the title's count word (read without its lock: a figure).
    if unsafe { (at(FREE_PAGES) as *const usize).read_volatile() } == 0 {
        NO_FREE.fetch_add(1, Relaxed);
    }
    SITE_CALLS.fetch_add(1, Relaxed);
    let (listed, empty) = count();
    KEPT_NOW.store(empty, Relaxed);
    KEPT_MAX.fetch_max(empty, Relaxed);
    if listed >= LISTED_DANGER {
        LISTED_HIGH.fetch_add(1, Relaxed);
    }
    if release_due(listed, empty, regions_limit(), budget_pages()) {
        // SAFETY: the function the call named, as it would have been
        // called (bytes compared at install).
        unsafe { std::mem::transmute::<usize, Release>(at(RELEASE))() };
        RUNS.fetch_add(1, Relaxed);
        KEPT_NOW.store(0, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_release_runs_at_either_bound() {
        assert!(!super::release_due(10, 100, 256, 1024));
        assert!(super::release_due(256, 0, 256, 1024));
        assert!(super::release_due(0, 1024, 256, 1024));
    }
}
