//! `LARP_FEED_ON_STALL=report|1` (off by default): the title's 30 s
//! watchdog fed from a stall watcher too, not only while a pipeline wait is
//! under way (`larp_gpu::pipeline`, `feed_watchdog_at`, which `run.rs`
//! starts).
//!
//! The watchdog (`larp_loader::watchdog_heartbeat`) ends the title when its
//! heartbeat has not changed for 30 looks a second apart. A long wait of
//! ours (the card, the line of submissions, a lock) with no frame begun is
//! not the title hanging, and should not end it.
//!
//! A thread of ours looks once a second. When no frame has begun for
//! [`AFTER_S`] seconds AND a wait of ours is open (the probe registered
//! with [`our_waits_from`]):
//! - `report`: nothing is written; the stall and what `1` would feed are
//!   counted and said once per stall.
//! - `1`: the heartbeat is raised by one, as the pipeline feeder does, for
//!   at most [`FEED_MOST_S`] seconds of one stall (a wait of ours stuck for
//!   good still ends the title then).
//!
//! The probe: whether a wait of ours is open lives in the graphics crate's
//! stall slots (`larp_gpu::our_wait_open`, registered in `run.rs`), looked
//! at each second: the feed stops the second no wait of ours is open, so a
//! title thread stuck on its own is never fed. With no probe registered,
//! `1` feeds nothing and says so once (the stall is still counted as in
//! `report`). When frames come again after a stall that was said, a line
//! gives the seconds fed (or, under `report`, that `1` would have fed).
//!
//! No must-be-zero counter: the `stall feed:` line says the stalls seen,
//! the seconds fed and the longest stall.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Seconds without a frame before the feed is considered.
pub const AFTER_S: u64 = 10;
/// The most seconds one stall is fed.
pub const FEED_MOST_S: u64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Report,
    Act,
}

pub(crate) fn parse(v: Option<&str>) -> Option<Mode> {
    match v.map(str::trim).unwrap_or("") {
        "report" => Some(Mode::Report),
        "1" | "on" => Some(Mode::Act),
        _ => None,
    }
}

static PROBE: OnceLock<fn() -> bool> = OnceLock::new();
static HEARTBEAT: AtomicUsize = AtomicUsize::new(0);
static STALLS: AtomicU64 = AtomicU64::new(0);
static FED: AtomicU64 = AtomicU64::new(0);
static WOULD: AtomicU64 = AtomicU64::new(0);
static LONGEST_S: AtomicU64 = AtomicU64::new(0);
static CAPPED: AtomicU64 = AtomicU64::new(0);
static STARTED: AtomicU64 = AtomicU64::new(0);

/// The probe `run.rs` registers: a wait of the graphics crate's open now
/// (`larp_gpu::our_wait_open`: a lock of ours, the card, the line, a wide
/// refresh, a pipeline).
pub fn layer_waits() -> bool {
    larp_gpu::our_wait_open()
}

/// Registers `f`: true while a wait of ours is open (a thread of ours
/// noted as waiting at a lock, the card, the line or a pipeline).
pub fn our_waits_from(f: fn() -> bool) {
    let _ = PROBE.set(f);
}

/// Starts the watcher if `LARP_FEED_ON_STALL` is set, for the title's
/// watchdog heartbeat at `heartbeat` (`larp_loader::watchdog_heartbeat`).
pub fn start(heartbeat: usize) {
    let Some(mode) = parse(std::env::var("LARP_FEED_ON_STALL").ok().as_deref()) else {
        return;
    };
    if heartbeat == 0 || STARTED.swap(1, Relaxed) != 0 {
        return;
    }
    HEARTBEAT.store(heartbeat, Relaxed);
    tracing::info!(
        "stall feed (LARP_FEED_ON_STALL={}): after {AFTER_S} s with no frame begun and a wait of ours open, {}; probe of our waits {}",
        if mode == Mode::Act { "1" } else { "report" },
        if mode == Mode::Act { format!("the title's watchdog is fed once a second, at most {FEED_MOST_S} s a stall") } else { "counted and said only".into() },
        if PROBE.get().is_some() { "registered" } else { "NOT registered (nothing is fed; stalls are still counted)" }
    );
    let _ = std::thread::Builder::new().name("larp-stall-feed".into()).spawn(move || watch(mode));
}

fn watch(mode: Mode) {
    let mut frame = larp_gpu::frame::current();
    let mut since = Instant::now();
    let mut fed_this = 0u64;
    let mut would_this = 0u64;
    let mut said = false;
    let mut said_no_probe = false;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let now = larp_gpu::frame::current();
        if now != frame {
            if said {
                tracing::info!(
                    "stall feed: frames again after {} s (frame {frame}); fed {fed_this} s, `1` would have fed {would_this} s (report)",
                    since.elapsed().as_secs()
                );
            }
            frame = now;
            since = Instant::now();
            fed_this = 0;
            would_this = 0;
            said = false;
            continue;
        }
        let s = since.elapsed().as_secs();
        if s < AFTER_S {
            continue;
        }
        LONGEST_S.fetch_max(s, Relaxed);
        let ours = PROBE.get().map(|f| f());
        if !said {
            STALLS.fetch_add(1, Relaxed);
        }
        match (mode, ours) {
            (Mode::Act, Some(true)) => {
                if fed_this < FEED_MOST_S {
                    let at = HEARTBEAT.load(Relaxed);
                    // SAFETY: the heartbeat of this build of the title
                    // (`larp_loader::watchdog_heartbeat`), an aligned 8-byte
                    // value in its mapped data; the title only stores times
                    // there and compares them.
                    unsafe { (*(at as *const AtomicU64)).fetch_add(1, Relaxed) };
                    fed_this += 1;
                    FED.fetch_add(1, Relaxed);
                    if !said {
                        tracing::warn!("stall feed: no frame begun for {s} s (frame {frame}) with a wait of ours open: the title's watchdog is fed (at most {FEED_MOST_S} s)");
                    }
                } else if fed_this == FEED_MOST_S {
                    fed_this += 1;
                    CAPPED.fetch_add(1, Relaxed);
                    tracing::warn!("stall feed: fed for {FEED_MOST_S} s of this stall; no longer (the watchdog may end the title)");
                }
            }
            (Mode::Act, None) => {
                if !said_no_probe {
                    said_no_probe = true;
                    tracing::warn!("stall feed: no frame begun for {s} s; no probe of our waits is registered, so nothing is fed");
                }
            }
            (Mode::Report, Some(true)) | (Mode::Report, None) => {
                // As `1` would: at most `FEED_MOST_S` a stall.
                if would_this < FEED_MOST_S {
                    would_this += 1;
                    WOULD.fetch_add(1, Relaxed);
                }
                if !said {
                    tracing::info!(
                        "stall feed (report): no frame begun for {s} s (frame {frame}); a wait of ours open: {}; `1` would feed the watchdog{}",
                        match ours {
                            Some(true) => "yes",
                            _ => "unknown (no probe)",
                        },
                        if ours.is_some() { "" } else { " only with a probe" }
                    );
                }
            }
            (_, Some(false)) => {
                if !said {
                    tracing::info!("stall feed: no frame begun for {s} s (frame {frame}) and no wait of ours open: not fed (the title's own stall)");
                }
            }
        }
        said = true;
    }
}

/// The summary's text.
pub fn text() -> String {
    format!(
        "stalls over {AFTER_S} s seen {}, seconds fed {}, seconds `1` would feed (report) {}, stalls fed to the cap {}, longest stall {} s, probe {}",
        STALLS.load(Relaxed),
        FED.load(Relaxed),
        WOULD.load(Relaxed),
        CAPPED.load(Relaxed),
        LONGEST_S.load(Relaxed),
        if PROBE.get().is_some() { "registered" } else { "not registered" }
    )
}

/// The end-of-run summary (nothing when not started).
pub fn at_exit() {
    if STARTED.load(Relaxed) != 0 {
        tracing::info!("stall feed: summary: {}", text());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(parse(None), None);
        assert_eq!(parse(Some("report")), Some(Mode::Report));
        assert_eq!(parse(Some("1")), Some(Mode::Act));
        assert_eq!(parse(Some("2")), None);
    }
}
