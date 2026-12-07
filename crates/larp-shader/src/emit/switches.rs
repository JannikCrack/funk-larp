//! Compile-time-for-cache shader lowering switches (`LARP_*`).
//!
//! Every switch defined here is registered in [`crate::SWITCHES`] so the disk
//! shader cache hashes their active values cleanly across runs. All of the
//! ported RTX 5070 Ti / Whiplash optimizations default ON (`true` or full safe
//! mask) and accept `=0` / `off` for instant A/B debugging.

use std::sync::OnceLock;

/// Parses a boolean env flag with a configurable default (`true` unless set
/// to `"0"`, `"off"`, `"false"`, or `"no"`).
fn env_bool(name: &str, default: bool) -> bool {
    match std::env::var(name) {
        Ok(v) => {
            let s = v.trim();
            if s.is_empty() {
                default
            } else {
                !(s == "0"
                    || s.eq_ignore_ascii_case("off")
                    || s.eq_ignore_ascii_case("false")
                    || s.eq_ignore_ascii_case("no"))
            }
        }
        Err(_) => default,
    }
}

/// Bitmask controlling safe NVIDIA Blackwell / RDNA-matched float
/// simplifications (`LARP_NV_FAST_FLOAT`, default [`fast_float::DEFAULT`]).
pub mod fast_float {
    /// Elide +/-0 sign tie-break around IEEE `fmax`/`fmin`.
    pub const MAX_MIN: u32 = 1;
    /// Collapse `med3` with two ordered non-NaN constants into 2 `fmin`/`fmax`.
    pub const MED3: u32 = 4;
    /// Elide `fract >= 1.0 -> 0.99999994` clamping guard.
    pub const FRACT: u32 = 8;
    /// Default active bitmask on RTX 5070 Ti (`MAX_MIN | MED3 | FRACT`).
    pub const DEFAULT: u32 = MAX_MIN | MED3 | FRACT;

    pub(super) fn parse(raw: Option<&str>) -> u32 {
        let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return DEFAULT;
        };
        if raw.eq_ignore_ascii_case("all")
            || raw.eq_ignore_ascii_case("on")
            || raw.eq_ignore_ascii_case("1")
        {
            return DEFAULT;
        }
        if raw == "0"
            || raw.eq_ignore_ascii_case("off")
            || raw.eq_ignore_ascii_case("none")
            || raw.eq_ignore_ascii_case("false")
        {
            return 0;
        }
        if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            return u32::from_str_radix(hex, 16)
                .map(|m| m & DEFAULT)
                .unwrap_or(DEFAULT);
        }
        if let Ok(num) = raw.parse::<u32>() {
            return num & DEFAULT;
        }
        let mut mask = 0u32;
        for tok in raw.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            match tok.to_ascii_lowercase().as_str() {
                "maxmin" | "max_min" => mask |= MAX_MIN,
                "med3" => mask |= MED3,
                "fract" => mask |= FRACT,
                "all" => mask |= DEFAULT,
                _ => {}
            }
        }
        mask
    }
}

/// Active [`fast_float`] bitmask (`LARP_NV_FAST_FLOAT`, default `13` =
/// `MAX_MIN | MED3 | FRACT`).
pub fn fast_float() -> u32 {
    static MASK: OnceLock<u32> = OnceLock::new();
    *MASK.get_or_init(|| {
        fast_float::parse(std::env::var("LARP_NV_FAST_FLOAT").ok().as_deref())
    })
}

/// Guard fault-slot address math (`place`) inside the missing-page branch and
/// use power-of-two masking instead of 13-op `URem(page, 4095)`
/// (`LARP_MEMORY_FAST_FAULT`, default ON).
pub fn memory_fast_fault() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_bool("LARP_MEMORY_FAST_FAULT", true))
}

/// Skip per-corner second-page checks on BVH nodes/triangles that always stay
/// within a single 64 KiB page (`LARP_BVH_SAME_PAGE`, default ON).
pub fn bvh_same_page() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_bool("LARP_BVH_SAME_PAGE", true))
}

/// Coalesce divergent guest global/BVH memory lookups over uniform page slots
/// via `WaveReadLaneFirst` waterfalling (`LARP_MEMORY_WATERFALL`, default OFF
/// on Wave32/NVIDIA where `NonUniformResourceIndex` is native; `=1` for AMD RDNA).
pub fn memory_waterfall() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_bool("LARP_MEMORY_WATERFALL", false))
}

/// Issue 16-byte aligned BVH node loads and 4×16B triangle node batches
/// (`LARP_BVH_VEC16`, default ON, decoupled from `LARP_MEMORY_WATERFALL`).
pub fn bvh_vec16() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_bool("LARP_BVH_VEC16", true))
}

/// Lower single-site `s_sendmsg(GS_ALLOC_REQ)` mesh shaders with dynamic
/// `setMeshOutputCounts` and dynamic primitive culling
/// (`LARP_MESH_DYNAMIC_COUNTS`, default ON).
pub fn mesh_dynamic_counts() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_bool("LARP_MESH_DYNAMIC_COUNTS", true))
}

/// Enable CFG trampoline threading, single-pred block fusion, and >256-block
/// cheap-reuse live-range capping in `bitcode::opt` (`LARP_OPT_CFG_MERGE`,
/// default ON).
pub fn opt_cfg_merge() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| env_bool("LARP_OPT_CFG_MERGE", true))
}

#[cfg(test)]
mod tests {
    use super::fast_float;

    #[test]
    fn fast_float_parsing() {
        assert_eq!(fast_float::parse(None), fast_float::DEFAULT);
        assert_eq!(fast_float::parse(Some("")), fast_float::DEFAULT);
        assert_eq!(fast_float::parse(Some("all")), fast_float::DEFAULT);
        assert_eq!(fast_float::parse(Some("0")), 0);
        assert_eq!(fast_float::parse(Some("off")), 0);
        assert_eq!(
            fast_float::parse(Some("maxmin,med3")),
            fast_float::MAX_MIN | fast_float::MED3
        );
        assert_eq!(fast_float::parse(Some("0x1f")), fast_float::DEFAULT);
    }
}
