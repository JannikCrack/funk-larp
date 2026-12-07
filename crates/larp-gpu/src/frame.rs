//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. Ours is a clock started by the first interval set, ticking
//! once per interval; the token is the frame number. Each event kind
//! (origin, vblank, flip) happens once per tick, so two waits for the same
//! kind never end on the same tick: the title polls the origin
//! with "token on time-out" (starting its next frame at once) and is paced
//! by a blocking wait for the flip before each present.
//!
//! shortcut: event offsets are ignored (every event is at the tick); tie
//! the clock to presentation if a title paces by them.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH: Duration = Duration::from_micros(16_667);

struct Clock {
    start: Instant,
    /// Interval the title passed to `set_interval` (before [`RATE_FLOOR_US`]).
    asked_interval: Duration,
    /// Effective interval (`asked_interval.max(rate_floor)`).
    interval: Duration,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);
static FRAME: AtomicU64 = AtomicU64::new(0);
/// Minimum frame interval in microseconds enforced from the title's `frame_rate`
/// setting (`0x660`: 30 -> 33_333 µs, 40 -> 25_000 µs, 60 -> 16_667 µs; 0 = unset).
///
/// The title sets its minimum game-clock step from `video.frameRateLimit`, but in
/// 40 fps mode (or after a live F10 toggle) can still call `SetFrameInterval(16667)`
/// (60 Hz), causing indoors/light scenes running at 55-60 fps to fast-forward 1.5x.
/// Enforcing `interval = asked.max(floor)` keeps game speed locked at 1.0x without
/// speeding up 30 fps cutscenes when `frame_rate = 60`.
static RATE_FLOOR_US: AtomicU64 = AtomicU64::new(0);

fn rate_floor_us_for_fps(fps: u32) -> u64 {
    match fps {
        0 => 0,
        30 => 33_333,
        40 => 25_000,
        60 => 16_667,
        n => 1_000_000 / u64::from(n),
    }
}

fn effective_interval(asked: Duration, floor_us: u64) -> Duration {
    if floor_us == 0 {
        asked
    } else {
        asked.max(Duration::from_micros(floor_us))
    }
}

/// Enforces a minimum frame-pacing interval matching the title's `frame_rate`
/// setting (`30`, `40`, `60`, or `0` to clear). Re-anchors an active clock
/// immediately so live F10 rate switches take effect without tick drift.
pub fn set_rate_floor(fps: u32) {
    let floor_us = rate_floor_us_for_fps(fps);
    let prev = RATE_FLOOR_US.swap(floor_us, Ordering::Relaxed);
    if prev == floor_us {
        return;
    }
    let mut guard = clock();
    if let Some(c) = guard.as_mut() {
        let interval = effective_interval(c.asked_interval, floor_us);
        if interval != c.interval {
            let first = LAST
                .iter()
                .map(|t| t.load(Ordering::Relaxed))
                .max()
                .unwrap_or(0);
            *c = Clock {
                start: Instant::now(),
                asked_interval: c.asked_interval,
                interval,
                first,
            };
            tracing::info!(
                fps,
                asked = ?c.asked_interval,
                ?interval,
                "frame interval: updated pacing floor from title frame_rate setting"
            );
        }
    } else if floor_us > 0 {
        tracing::info!(
            fps,
            floor_us,
            "frame interval: armed pacing floor from title frame_rate setting"
        );
    }
}

fn clock() -> std::sync::MutexGuard<'static, Option<Clock>> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Device method: a frame every `length` microseconds. The period is how
/// many intervals a frame may take to reach the display (pipeline depth),
/// not part of the rate.
pub(crate) extern "system" fn set_interval(
    _: This,
    _output: This,
    length: u32,
    _period: u32,
    _flags: u32,
) -> HRESULT {
    let asked_interval = match length {
        0 => SIXTIETH,
        us => Duration::from_micros(u64::from(us)),
    };
    let floor_us = RATE_FLOOR_US.load(Ordering::Relaxed);
    let interval = effective_interval(asked_interval, floor_us);
    if interval != asked_interval {
        tracing::info!(
            asked = ?asked_interval,
            ?interval,
            "frame interval: asked by the title (clamped to frame_rate floor)"
        );
    } else {
        tracing::info!(?interval, "frame interval: asked by the title");
    }
    // A new interval starts from now, after the last tick handed out.
    let first = LAST
        .iter()
        .map(|t| t.load(Ordering::Relaxed))
        .max()
        .unwrap_or(0);
    *clock() = Some(Clock {
        start: Instant::now(),
        asked_interval,
        interval,
        first,
    });
    S_OK
}

/// Device method: events are scheduled at every tick.
pub(crate) extern "system" fn schedule(
    _: This,
    _kind: u32,
    _offset: u32,
    _list: *const u8,
    _flags: u32,
) -> HRESULT {
    S_OK
}

/// Frames begun so far (frame waits that ended).
pub fn current() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// Per event kind (origin, vblank, flip and later kinds): the last tick a
/// wait for it ended on.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[(kind as usize).min(LAST.len() - 1)]
}

/// The next tick after now and after the last one a wait for `kind` ended
/// on (an event happens once per tick: a wait woken a little early must not
/// let the next one end on the same tick), and how long until it.
fn next_tick(kind: u32) -> (u64, Duration, Duration) {
    let mut clock = clock();
    let c = clock.get_or_insert_with(|| {
        let floor_us = RATE_FLOOR_US.load(Ordering::Relaxed);
        Clock {
            start: Instant::now(),
            asked_interval: SIXTIETH,
            interval: effective_interval(SIXTIETH, floor_us),
            first: 0,
        }
    });
    let elapsed = c.start.elapsed().as_nanos();
    let interval = c.interval;
    let interval_ns = interval.as_nanos().max(1);
    let tick =
        (c.first + (elapsed / interval_ns + 1) as u64).max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - c.first) * interval_ns;
    (
        tick,
        Duration::from_nanos(at.saturating_sub(elapsed) as u64),
        interval,
    )
}
/// Final spin-wait tail for sub-millisecond frame pacing on Windows, avoiding
/// coarse `std::thread::sleep` quantum overshoots near 30/40 FPS tick edges.
const PACE_SPIN_TAIL: Duration = Duration::from_micros(1_500);

fn sleep_precise(dur: Duration) {
    if dur.is_zero() {
        return;
    }
    let deadline = Instant::now() + dur;
    if let Some(coarse) = dur.checked_sub(PACE_SPIN_TAIL)
        && !coarse.is_zero()
    {
        std::thread::sleep(coarse);
    }
    while Instant::now() < deadline {
        std::hint::spin_loop();
    }
}
/// Device method: blocks until the next tick (or the time-out); an origin
/// wait then hands out the new frame's token. Other events keep the token
/// the title passes. Ticks are absolute (start plus whole intervals), so
/// lateness never accumulates.
pub(crate) extern "system" fn wait(
    _: This,
    kind: u32,
    timeout_ms: u32,
    _list: *const u8,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    larp_tracy::title_thread_name("title: waits for frame events");
    crate::host::hint_hot_title_thread("title-submit");
    let _zones = crate::submitzones::enter(crate::submitzones::Place::FrameWait);
    let origin = kind == ORIGIN;
    let (mut tick, mut wait, interval) = next_tick(kind);
    let limit = Duration::from_millis(u64::from(timeout_ms));
    // A poll: its time is up before the clock's next tick can come.
    let _timed = crate::framewaits::call(if limit < interval {
        crate::framewaits::Call::EventPoll
    } else {
        crate::framewaits::Call::EventWait
    });
    // A blocking wait for an event that has happened since the last wait
    // for it ended (a frame took longer than a tick) ends at once, on the
    // tick that passed: sleeping on to the next one cost 17 ms of every
    // 730 ms frame (one run: "2.0 frame waits sleeping 16.8 ms"). Polls (a
    // time-out shorter than a tick) answer as before.
    if limit >= wait && tick > last(kind).load(Ordering::Relaxed) + 1 {
        tick -= 1;
        wait = Duration::ZERO;
    }
    crate::framewaits::slept(wait.min(limit).as_micros() as u64);
    let hr = if wait > limit {
        sleep_precise(limit);
        TIMEOUT
    } else {
        sleep_precise(wait);
        last(kind).fetch_max(tick, Ordering::Relaxed);
        S_OK
    };
    #[cfg(feature = "diagnostics")]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait.min(limit).as_micros() as u64);
    }
    // A frame begun on a time-out takes no tick: its flip still does.
    if origin && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        // Tokens count frames (consecutive), not ticks.
        let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        // The title's frame as it begins one: the origin event's new token.
        larp_tracy::frame_mark_named!("title frame (origin event)");
        crate::host::tick();
        crate::stall::start();
        crate::reflex::submit_begin();
        if !token.is_null() {
            // SAFETY: checked non-null; the title passes its token.
            unsafe { token.write(frame) };
        }
    }
    #[cfg(feature = "diagnostics")]
    tracing::trace!(
        kind,
        timeout_ms,
        flags,
        hr,
        tick,
        wait_us = wait.as_micros() as u64,
        frame = current(),
        "frame wait: returned"
    );
    hr
}

/// Device method: no statistics are kept, so none are returned.
pub(crate) extern "system" fn statistics(
    _: This,
    _token: u64,
    _kinds: u32,
    count: *mut u32,
    _out: *mut u8,
) -> HRESULT {
    if !count.is_null() {
        // SAFETY: checked non-null.
        unsafe { count.write(0) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_precise_handles_zero_and_hits_short_deadline() {
        let t0 = Instant::now();
        sleep_precise(Duration::ZERO);
        assert!(t0.elapsed() < Duration::from_millis(5));

        let target = Duration::from_millis(4);
        let t1 = Instant::now();
        sleep_precise(target);
        assert!(t1.elapsed() >= target);
    }

    #[test]
    fn rate_floor_clamps_60hz_title_interval_for_40_and_30_fps_without_speeding_up_cutscenes() {
        let sixty = Duration::from_micros(16_667);
        let forty = Duration::from_micros(25_000);
        let thirty = Duration::from_micros(33_333);

        // 40 fps setting with 60 Hz SetFrameInterval (the indoor 1.5x fast-forward bug) -> clamped to 25 ms.
        assert_eq!(effective_interval(sixty, rate_floor_us_for_fps(40)), forty);
        // 30 fps setting with 60 Hz SetFrameInterval -> clamped to 33.333 ms.
        assert_eq!(effective_interval(sixty, rate_floor_us_for_fps(30)), thirty);
        // 60 fps setting with 60 Hz SetFrameInterval -> stays 16.667 ms.
        assert_eq!(effective_interval(sixty, rate_floor_us_for_fps(60)), sixty);
        // 60 fps setting during a 30 fps cutscene -> never speeds up the cutscene!
        assert_eq!(effective_interval(thirty, rate_floor_us_for_fps(60)), thirty);
        // Unset floor -> passes asked interval through unchanged.
        assert_eq!(effective_interval(sixty, rate_floor_us_for_fps(0)), sixty);
    }
}
