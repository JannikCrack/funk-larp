//! `LARP_DRIVER_CACHE_TRIM=report|1|<seconds>`: the graphics driver's
//! shader cache files, mapped into the process, kept out of its working set
//! (ported from gimzzylarpv4's module of this name, by Gimzzy: a report
//! mode, counters and a re-check of each view before each piece). Off
//! unless `LARP_DRIVER_CACHE_TRIM` is set.
//!
//! The driver maps its disk cache of compiled shaders whole into the
//! process (a file under `...\NVIDIA\DXCache\`), and the pages it has read
//! stay in the process's working set: in the newer tree's run, views of 8
//! and 2 GB with 6.9 GB of them in memory of a working set of 17.5 GB, while
//! the PC had under 1 GB available. They are pages of a file, shared, so no
//! private column shows them. The driver reads most of its file at the
//! start and afterwards only the entries of the pipelines it makes.
//!
//! So each view is taken out of the working set once, at the first look
//! that finds it. A thread of its own looks [`LOOKS`] times, the switch's
//! seconds apart (60 for `report` and `1`), then ends. `VirtualUnlock` on
//! memory that is not locked takes the pages out of the working set: clean
//! file pages go to the standby list, still in RAM and counted available;
//! a later read is a soft fault (or a read of the file if the system reused
//! the page). Pieces of [`PIECE`] bytes with a 2 ms pause between, so other
//! threads' page faults do not wait on the working set's lock for long.
//!
//! - `report`: each look finds the views and measures how much of them is
//!   in the working set (`QueryWorkingSetEx` in pieces); nothing is taken out.
//! - `1` (or a number of seconds of 2 and up): as `report`, and each new
//!   view is taken out; the next looks measure what came back.
//!
//! Counters (a line a look and one at exit): views, mapped MB, resident MB
//! before and after, MB taken out (released), MB of released views back in
//! the working set at the next look (the driver reading entries again:
//! expected small, not zero); MUST BE ZERO: pieces not taken out because the
//! range was no longer that view when its turn came (a view the driver let
//! go between the look and the trim: nothing of it is touched then).
//!
//! Cost: none with the switch unset. On: a thread that wakes [`LOOKS`]
//! times; each look one `VirtualQuery` walk of the address space and one
//! `QueryWorkingSetEx` per 64 MiB of the views (printed in ms).

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Looks for views, then the thread ends.
const LOOKS: u32 = 5;
const PIECE: usize = 64 << 20;
const PAGE: usize = 4096;

/// Seconds between looks and whether views are taken out; `None` off.
fn switch() -> Option<(u64, bool)> {
    let v = std::env::var("LARP_DRIVER_CACHE_TRIM").ok()?;
    match v.trim() {
        "report" => Some((60, false)),
        "1" => Some((60, true)),
        s => s.parse::<u64>().ok().filter(|&n| n >= 2).map(|n| (n, true)),
    }
}

/// Views at the last look, their mapped bytes, their resident bytes at the
/// last look (after any trim), bytes taken out since the start, bytes of
/// released views back in the working set at later looks, pieces skipped
/// as the range was no longer that view (must be 0).
static FIG: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];
static LOOKED: AtomicU64 = AtomicU64::new(0);

/// Views, mapped bytes, resident at the last look,
/// taken out since the start, back since; `None` before a look.
#[allow(dead_code)]
pub(crate) fn figures() -> Option<[u64; 5]> {
    (LOOKED.load(Relaxed) > 0).then(|| std::array::from_fn(|i| FIG[i].load(Relaxed)))
}

/// Whether a mapped file is the driver's shader cache, by its path as the
/// system gives it (`\Device\HarddiskVolumeN\...\NVIDIA\DXCache\x.nvph`).
pub(crate) fn is_driver_cache(path: &str) -> bool {
    path.to_ascii_lowercase().contains("\\nvidia\\dxcache\\")
}

/// Starts the thread once, if the switch asks (called from the 5 s perf line).
pub(crate) fn start() {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, Relaxed) {
        return;
    }
    let Some((every, trim)) = switch() else { return };
    tracing::info!(
        "LARP_DRIVER_CACHE_TRIM: the driver's shader cache views {} ({LOOKS} looks {every} s apart)",
        if trim { "taken out of the working set once each" } else { "measured, not taken out (report)" }
    );
    crate::stall::on_exit(at_exit);
    let _ = std::thread::Builder::new().name("larp driver cache".into()).spawn(move || run(every, trim));
}

fn run(every: u64, trim: bool) {
    let mut done: Vec<(usize, usize)> = Vec::new();
    for look in 1..=LOOKS {
        std::thread::sleep(Duration::from_secs(every));
        let t0 = Instant::now();
        let views = find();
        let mapped: u64 = views.iter().map(|v| v.1 as u64).sum();
        // What came back in views taken out at earlier looks (still mapped).
        let back: u64 = done.iter().filter(|d| views.contains(d)).map(|&(b, l)| resident(b, l)).sum();
        FIG[4].fetch_add(back, Relaxed);
        let fresh: Vec<(usize, usize)> = views.iter().filter(|v| !done.iter().any(|d| d.0 == v.0)).copied().collect();
        let before: u64 = fresh.iter().map(|&(b, l)| resident(b, l)).sum();
        let ws_before = working_set();
        let mut after = before;
        let mut skipped = 0;
        if trim && !fresh.is_empty() {
            for &(base, len) in &fresh {
                skipped += take_out(base, len);
            }
            after = fresh.iter().map(|&(b, l)| resident(b, l)).sum();
            done.extend(fresh.iter().copied());
            FIG[3].fetch_add(before.saturating_sub(after), Relaxed);
            FIG[5].fetch_add(skipped, Relaxed);
        }
        let ws_after = working_set();
        // Every view is either new at this look or taken out earlier.
        let all_resident = back + after;
        FIG[0].store(views.len() as u64, Relaxed);
        FIG[1].store(mapped, Relaxed);
        FIG[2].store(all_resident, Relaxed);
        LOOKED.store(u64::from(look), Relaxed);
        let mb = |b: u64| b >> 20;
        tracing::info!(
            "driver shader cache (LARP_DRIVER_CACHE_TRIM), look {look} of {LOOKS}: {} views of {} MB mapped; new views {} \
             with {} MB in the working set{}; views taken out earlier back in the working set {} MB; working set {} -> \
             {} MB; pieces skipped as the range was no longer that view {} (must be 0); {} ms",
            views.len(),
            mb(mapped),
            fresh.len(),
            mb(before),
            if trim && !fresh.is_empty() {
                format!(", {} MB after taking them out ({} MB released)", mb(after), mb(before.saturating_sub(after)))
            } else if trim {
                String::new()
            } else {
                " (report: left in)".to_owned()
            },
            mb(back),
            mb(ws_before),
            mb(ws_after),
            skipped,
            t0.elapsed().as_millis(),
        );
    }
}

fn at_exit() {
    if LOOKED.load(Relaxed) == 0 {
        return;
    }
    let f: [u64; 6] = std::array::from_fn(|i| FIG[i].load(Relaxed));
    tracing::info!(
        "driver shader cache (LARP_DRIVER_CACHE_TRIM) at exit: {} looks; {} views of {} MB mapped at the last; released \
         since the start {} MB; back in the working set at later looks {} MB; pieces skipped as the range was no longer \
         that view {} (must be 0)",
        LOOKED.load(Relaxed),
        f[0],
        f[1] >> 20,
        f[3] >> 20,
        f[4] >> 20,
        f[5],
    );
}

/// The process's working set in bytes.
fn working_set() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.WorkingSetSize as u64
}

fn query(at: usize) -> Option<windows_sys::Win32::System::Memory::MEMORY_BASIC_INFORMATION> {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: plain data filled in by the query.
    let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    (unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) } != 0).then_some(m)
}

/// The views of the driver's shader cache in the process: base and length.
pub(crate) fn find() -> Vec<(usize, usize)> {
    use windows_sys::Win32::System::Memory::MEM_MAPPED;
    use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut views = Vec::new();
    let mut at = 0usize;
    let mut name = [0u16; 1024];
    while let Some(m) = query(at) {
        let base = m.BaseAddress as usize;
        // One entry per view: its first region (a view's regions share its allocation base).
        if m.Type == MEM_MAPPED && m.AllocationBase as usize == base {
            // SAFETY: our own process; `name` holds that many characters.
            let n = unsafe { K32GetMappedFileNameW(GetCurrentProcess(), base as *const _, name.as_mut_ptr(), name.len() as u32) };
            if n > 0 && is_driver_cache(&String::from_utf16_lossy(&name[..n as usize])) {
                views.push((base, view_len(base)));
            }
        }
        match base.checked_add(m.RegionSize) {
            Some(next) if next > at => at = next,
            _ => break,
        }
    }
    views
}

/// The length of the view at `base`: its regions while they share it as
/// their allocation base.
fn view_len(base: usize) -> usize {
    let mut at = base;
    while let Some(m) = query(at) {
        if m.AllocationBase as usize != base {
            break;
        }
        at = m.BaseAddress as usize + m.RegionSize;
    }
    at - base
}

/// Whether `at` still lies in a mapped view whose allocation base is `base`.
fn still_view(base: usize, at: usize) -> bool {
    query(at).is_some_and(|m| {
        m.Type == windows_sys::Win32::System::Memory::MEM_MAPPED && m.AllocationBase as usize == base
    })
}

/// Bytes of `[base, base + len)` in the working set, by `QueryWorkingSetEx`
/// a piece at a time with a 1 ms pause between.
pub(crate) fn resident(base: usize, len: usize) -> u64 {
    use windows_sys::Win32::System::ProcessStatus::K32QueryWorkingSetEx;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut q: Vec<[usize; 2]> = Vec::with_capacity(PIECE / PAGE);
    let mut pages = 0u64;
    let mut at = base;
    while at < base + len {
        let n = PIECE.min(base + len - at);
        q.clear();
        q.extend((0..n / PAGE).map(|i| [at + i * PAGE, 0]));
        // SAFETY: our own process; `q` holds that many entries of two words
        // (address, attributes), as the call's structure is laid out.
        if unsafe { K32QueryWorkingSetEx(GetCurrentProcess(), q.as_mut_ptr().cast(), (q.len() * 16) as u32) } != 0 {
            pages += q.iter().filter(|e| e[1] & 1 != 0).count() as u64;
        }
        at += n;
        std::thread::sleep(Duration::from_millis(1));
    }
    pages * PAGE as u64
}

/// Takes `[base, base + len)` out of the working set, [`PIECE`] bytes at a
/// time with 2 ms between, each piece only while the range is still that
/// view. Returns the pieces skipped (must be 0).
pub(crate) fn take_out(base: usize, len: usize) -> u64 {
    use windows_sys::Win32::System::Memory::VirtualUnlock;
    let mut at = base;
    let mut skipped = 0;
    while at < base + len {
        let n = PIECE.min(base + len - at);
        if !still_view(base, at) {
            skipped += (base + len - at).div_ceil(PIECE) as u64;
            break;
        }
        // SAFETY: a view of the process's own, checked just above; on memory
        // that is not locked the call fails with ERROR_NOT_LOCKED and has
        // taken the pages out of the working set.
        unsafe { VirtualUnlock(at as *const _, n) };
        at += n;
        std::thread::sleep(Duration::from_millis(2));
    }
    skipped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_driver_cache() {
        assert!(is_driver_cache(r"\Device\HarddiskVolume3\Users\x\AppData\Local\NVIDIA\DXCache\408da91c99a368bd.nvph"));
        assert!(is_driver_cache(r"\Device\HarddiskVolume3\Users\x\AppData\Local\NVIDIA\DxCache\0002a91c.nvph"));
        assert!(!is_driver_cache(r"\Device\HarddiskVolume3\Users\x\AppData\Local\D3DSCache\31ef\a.dxcache-shm"));
    }
}
