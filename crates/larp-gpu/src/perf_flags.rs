//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Every optimization defaults to ON; set `<FLAG>=0` or `<FLAG>=off` to
//! disable it for A/B testing without rebuilding.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Whether a flag's value leaves its optimization on: unset, or anything but
/// `0` / `off`. The value is trimmed first: `set LARP_OPT_COPY_BATCH=0 ` in a
/// `.cmd` keeps the space, and the switch must still turn the path off.
fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

#[inline]
pub(crate) fn fast_heap_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_FAST_HEAP_TABLES", "fast heap table cache")
}

#[inline]
pub(crate) fn opt_copy_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_COPY_BATCH", "copy-upload batching & coalescing")
}

#[inline]
pub(crate) fn opt_view_mirror() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_VIEW_MIRROR", "descriptor view mirror fast path")
}

#[inline]
pub(crate) fn opt_list_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_LIST_REUSE", "command-list reset/recycle fast path")
}

#[inline]
pub(crate) fn opt_release_held() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "LARP_OPT_RELEASE_HELD",
        "non-blocking release_held + bounded COM reaper",
    )
}

#[inline]
pub(crate) fn opt_skip_untouched_lists() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "LARP_OPT_SKIP_UNTOUCHED_LISTS",
        "skip submitting untouched title command lists",
    )
}

/// Opt-in boolean helper (defaults to OFF unless explicitly set to `1`/`on`/`true`).
fn opt_in_flag(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_some_and(|v| {
            v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true")
        })
}

#[inline]
fn env_opt_in(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = opt_in_flag(std::env::var_os(var).as_deref());
        if on {
            tracing::info!(on, "perf: {label} ({var})");
        }
        on
    })
}

/// Opt-in early copy-queue kick (`LARP_EARLY_COPY_KICK=1`, default OFF).
#[inline]
pub(crate) fn early_copy_kick() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_opt_in(&ON, "LARP_EARLY_COPY_KICK", "early copy-queue kick ahead of submission prep")
}

/// Opt-in high-priority D3D12 copy queue (`LARP_COPY_QUEUE_HIGH_PRIO=1`, default OFF).
#[inline]
pub(crate) fn copy_queue_high_prio() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_opt_in(&ON, "LARP_COPY_QUEUE_HIGH_PRIO", "high-priority D3D12 copy queue")
}

/// Default direct-queue upload threshold: `0` (OFF by default; opt-in via `LARP_DIRECT_COPY_KB=<kb>|all`).
const DEFAULT_DIRECT_COPY_BYTES: u64 = 0;

fn parse_direct_copy_limit(value: Option<&std::ffi::OsStr>) -> u64 {
    let Some(raw) = value.and_then(|v| v.to_str()).map(str::trim) else {
        return DEFAULT_DIRECT_COPY_BYTES;
    };
    if raw.is_empty() || raw.eq_ignore_ascii_case("off") || raw == "0" {
        return 0;
    }
    if raw.eq_ignore_ascii_case("all") || raw.eq_ignore_ascii_case("max") {
        return u64::MAX;
    }
    match raw.parse::<u64>() {
        Ok(kb) => kb.saturating_mul(1024),
        Err(_) => DEFAULT_DIRECT_COPY_BYTES,
    }
}

/// Opt-in byte threshold for inlining eligible `GRAPHICS`-queue uploads directly on
/// `GRAPHICS` (`LARP_DIRECT_COPY_KB`, default `0` = OFF; set `<kb>` or `all` to opt in).
#[inline]
pub(crate) fn direct_copy_limit_bytes() -> u64 {
    static LIMIT: OnceLock<u64> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        let bytes = parse_direct_copy_limit(std::env::var_os("LARP_DIRECT_COPY_KB").as_deref());
        if bytes == u64::MAX {
            tracing::info!("perf: direct-queue buffer upload fast path (LARP_DIRECT_COPY_KB=all)");
        } else if bytes > 0 {
            tracing::info!(
                kb = bytes / 1024,
                "perf: direct-queue buffer upload fast path (LARP_DIRECT_COPY_KB)"
            );
        }
        bytes
    })
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_DIRECT_COPY_BYTES, flag_on, opt_in_flag, parse_direct_copy_limit};
    use std::ffi::OsStr;

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new(""))));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n"] {
            assert!(
                !flag_on(Some(OsStr::new(v))),
                "{v:?} should turn the flag off"
            );
        }
    }

    #[test]
    fn opt_in_flag_defaults_off_and_accepts_explicit_on_values() {
        assert!(!opt_in_flag(None));
        for v in ["", "0", "off", "false", "garbage"] {
            assert!(!opt_in_flag(Some(OsStr::new(v))), "{v:?} should stay off");
        }
        for v in ["1", "on", "ON", "true", " TRUE ", " 1\r\n"] {
            assert!(opt_in_flag(Some(OsStr::new(v))), "{v:?} should enable opt-in");
        }
    }

    #[test]
    fn direct_copy_limit_parses_defaults_kb_off_and_all() {
        assert_eq!(DEFAULT_DIRECT_COPY_BYTES, 0);
        assert_eq!(parse_direct_copy_limit(None), DEFAULT_DIRECT_COPY_BYTES);
        assert_eq!(parse_direct_copy_limit(Some(OsStr::new(""))), DEFAULT_DIRECT_COPY_BYTES);
        assert_eq!(parse_direct_copy_limit(Some(OsStr::new("0"))), 0);
        assert_eq!(parse_direct_copy_limit(Some(OsStr::new(" off "))), 0);
        assert_eq!(parse_direct_copy_limit(Some(OsStr::new("256"))), 256 << 10);
        assert_eq!(parse_direct_copy_limit(Some(OsStr::new(" 1024 "))), 1024 << 10);
        assert_eq!(parse_direct_copy_limit(Some(OsStr::new("all"))), u64::MAX);
        assert_eq!(parse_direct_copy_limit(Some(OsStr::new("MAX"))), u64::MAX);
        assert_eq!(parse_direct_copy_limit(Some(OsStr::new("garbage"))), DEFAULT_DIRECT_COPY_BYTES);
    }
}
