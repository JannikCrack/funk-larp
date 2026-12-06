//! Screen-effect shader strips ported from Darner (`tyr0nsur/Darner`,
//! originally from VIda / VI-Patch) without touching `larp-shader` or
//! `shader_cache.rs` so all ~84,000 cached shader translations stay valid.
//!
//! Each toggle is off unless its environment variable is set (`1`/`on`/`true`):
//! - `LARP_NO_VIGNETTE`: removes the PostFX composite vignette (`ApplyVignette`).
//! - `LARP_NO_SCREEN_GRADIENT`: removes the dark-edges screen gradient in both
//!   `PS_Composite*` and `CS_ComputeLuminanceBilateralGrid` (keeping local
//!   exposure aligned without grid block artifacts).
//! - `LARP_NO_SCREEN_OVERLAY`: removes the PostFX composite full-screen overlay.
//! - `LARP_NO_DOF`: zeroes the circle-of-confusion clamp in depth-of-field
//!   shaders so everything stays in focus.
//!
//! Only the ~5-15 PostFX shaders matching the exact GFX10 instruction shapes
//! are patched and translated on the fly; their compiled D3D12 PSO blobs cache
//! separately on disk under their patched DXIL hash. Every other shader uses
//! the untouched disk shader cache.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use larp_shader::emit::HostShader;
use larp_shader::gfx10::{self, Fields, Operand};
use larp_shader::{Container, HwStage, NativeProgram, ShaderError};

/// Which shader-side screen effects a translation strips.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Strips {
    pub vignette: bool,
    pub overlay: bool,
    pub gradient: bool,
    pub dof: bool,
}

impl Strips {
    pub fn any(self) -> bool {
        self != Strips::default()
    }
}

/// `s_cbranch_scc1 +83` and the `s_branch +83` that replaces it.
const GUARD: u32 = 0xbf85_0053;
const ALWAYS: u32 = 0xbf82_0053;

static PATCHED_COUNT: AtomicU64 = AtomicU64::new(0);

fn env_on(name: &str) -> bool {
    std::env::var(name).ok().is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "on" | "true" | "yes"
        )
    })
}

/// The process-wide screen-effect strips requested via `LARP_NO_*` env vars.
pub(crate) fn asked() -> Strips {
    static ASKED: OnceLock<Strips> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let strips = Strips {
            vignette: env_on("LARP_NO_VIGNETTE"),
            overlay: env_on("LARP_NO_SCREEN_OVERLAY"),
            gradient: env_on("LARP_NO_SCREEN_GRADIENT"),
            dof: env_on("LARP_NO_DOF"),
        };
        if strips.any() {
            tracing::info!(
                vignette = strips.vignette,
                dark_edges_gradient = strips.gradient,
                screen_overlay = strips.overlay,
                dof = strips.dof,
                "postfx: screen-effect strips enabled (zero shader-cache invalidation)"
            );
        }
        strips
    })
}

/// The vignette's guard (`PS_Composite*` and `PS_LateComposite` share an
/// inline `ApplyVignette` block behind one constant):
/// `s_buffer_load_dwordx4 s[d:d+3], _, 544` ; `s_waitcnt` ;
/// `s_cmp_eq_u32 s[d+3], 0` ; `s_cbranch_scc1 +83`. Returns `(byte_offset, word)`.
fn vignette_branch(native: &NativeProgram) -> Option<(usize, u32)> {
    if native.stage != HwStage::Ps {
        return None;
    }
    let insns = gfx10::decode(&native.code).ok()?;
    insns.windows(4).find_map(|w| {
        let [load, wait, cmp, branch] = w else { return None };
        if load.name() != Some("s_buffer_load_dwordx4")
            || wait.name() != Some("s_waitcnt")
            || cmp.name() != Some("s_cmp_eq_u32")
            || branch.name() != Some("s_cbranch_scc1")
            || branch.words.first().copied() != Some(GUARD)
        {
            return None;
        }
        let Fields::Smem {
            data: Some(Operand::Scalar { code: d, dwords: 4 }),
            offset: 544,
            ..
        } = load.fields(native.wave64)
        else {
            return None;
        };
        let Fields::Sop { src, .. } = cmp.fields(native.wave64) else {
            return None;
        };
        let weight = [
            Operand::Scalar { code: d.saturating_add(3), dwords: 1 },
            Operand::Const(128),
        ];
        (src.as_slice() == weight).then_some((branch.offset, ALWAYS))
    })
}

/// The PostFX composite's screen overlay (`LARP_NO_SCREEN_OVERLAY=1`):
/// `s_buffer_load_dwordx4 s[d:d+3], _, offset=1152` ... `s_cmp_eq_u32 s[d+3], 0`
/// ... `s_cbranch_scc1` over the blend. Replaced with an unconditional `s_branch`
/// to the same target.
fn find_postfx_overlay_branch(native: &NativeProgram) -> Option<(usize, u32)> {
    if native.stage != HwStage::Ps {
        return None;
    }
    let insns = gfx10::decode(&native.code).ok()?;
    let load = insns.iter().position(|i| {
        i.name() == Some("s_buffer_load_dwordx4")
            && matches!(
                i.fields(native.wave64),
                Fields::Smem { data: Some(Operand::Scalar { dwords: 4, .. }), offset: 1152, .. }
            )
    })?;
    let Fields::Smem { data: Some(Operand::Scalar { code: d, .. }), .. } = insns[load].fields(native.wave64) else {
        return None;
    };
    let weight = [
        Operand::Scalar { code: d.saturating_add(3), dwords: 1 },
        Operand::Const(128),
    ];
    let cmp = load
        + insns[load..].iter().position(|i| {
            i.name() == Some("s_cmp_eq_u32")
                && matches!(i.fields(native.wave64), Fields::Sop { ref src, .. } if src.as_slice() == weight)
        })?;
    for i in &insns[cmp + 1..] {
        match i.name() {
            Some("s_cbranch_scc1") => {
                let word = *i.words.first()?;
                return Some((i.offset, 0xbf82_0000 | (word & 0xffff)));
            }
            Some(name) if name.starts_with("v_") || name == "s_waitcnt" || name == "s_nop" => {}
            _ => return None,
        }
    }
    None
}

/// The PostFX composite's screen gradient (`LARP_NO_SCREEN_GRADIENT=1`, the
/// timecycle's `postfx_grad_*` / "No Dark Edges"). Replaces the six one-word
/// `v_mul_legacy_f32` instructions in `PS_Composite*_97148495` with multiplies
/// by inline `1.0` (`0xf2`).
fn find_postfx_gradient_muls(native: &NativeProgram) -> Option<[(usize, u32); 6]> {
    if native.stage != HwStage::Ps {
        return None;
    }
    let insns = gfx10::decode(&native.code).ok()?;
    let load16 = |i: &gfx10::Instruction, at: i32| {
        i.name() == Some("s_buffer_load_dwordx16")
            && matches!(
                i.fields(native.wave64),
                Fields::Smem { data: Some(Operand::Scalar { dwords: 16, .. }), offset, .. } if offset == at
            )
    };
    let start = insns.iter().position(|i| load16(i, 0x290))?;
    let horizontal = start + insns[start..].iter().position(|i| load16(i, 0x2d0))?;
    let end = horizontal + insns[horizontal..].iter().position(|i| i.name() == Some("s_cbranch_scc1"))?;
    let last_writer = |k: usize, r: u32| (start..k).rev().find(|&j| writes_vgpr(&insns[j], r));
    let lerp_on = |k: usize, r: u32, uv: u32| {
        last_writer(k, r)
            .is_some_and(|j| matches!(insns[j].words.as_slice(), &[w] if w >> 25 == 0x2b && (w >> 9) & 0xff == uv))
    };
    // (vdst, vsrc1, src0 as a VGPR) of a one-word VOP2 v_mul_legacy_f32.
    let mul = |i: &gfx10::Instruction| -> Option<(u32, u32, u32)> {
        let &[w] = i.words.as_slice() else { return None };
        let src0 = w & 0x1ff;
        (i.name() == Some("v_mul_legacy_f32") && w >> 25 == 0x07 && src0 >= 256)
            .then(|| ((w >> 17) & 0xff, (w >> 9) & 0xff, src0 - 256))
    };
    let mut firsts: Vec<(usize, u32, u32)> = Vec::new();
    let mut seconds: Vec<(usize, u32, u32, usize)> = Vec::new();
    for k in horizontal..end {
        let Some((d, s1, s0)) = mul(&insns[k]) else {
            continue;
        };
        let pair = [(s0, s1), (s1, s0)];
        if let Some(&(_, c)) = pair.iter().find(|&&(g, c)| lerp_on(k, g, 5) && !lerp_on(k, c, 5)) {
            firsts.push((k, d, c));
        } else if let Some((a, j)) = pair.iter().find_map(|&(a, h)| {
            let j = last_writer(k, a)?;
            (lerp_on(k, h, 4) && firsts.iter().any(|f| f.0 == j)).then_some((a, j))
        }) {
            seconds.push((k, d, a, j));
        }
    }
    if firsts.len() != 3 || seconds.len() != 3 {
        return None;
    }
    let mut paired: Vec<usize> = seconds.iter().map(|s| s.3).collect();
    paired.sort_unstable();
    paired.dedup();
    if paired.len() != 3 {
        return None;
    }
    const ONE: u32 = 0xf2; // the inline constant 1.0
    let op = |vdst: u32, vsrc1: u32| 0x0e00_0000 | (vdst << 17) | (vsrc1 << 9) | ONE;
    let mut out = [(0, 0); 6];
    for (n, (k, d, src)) in firsts
        .iter()
        .copied()
        .chain(seconds.iter().map(|&(k, d, a, _)| (k, d, a)))
        .enumerate()
    {
        out[n] = (insns[k].offset, op(d, src));
    }
    Some(out)
}

/// The local-exposure bilateral grid's copy of the screen gradient
/// (`CS_ComputeLuminanceBilateralGrid`). Must be patched together with the
/// composite gradient so local exposure does not show block artifacts.
fn find_grid_gradient_muls(native: &NativeProgram) -> Option<[(usize, u32); 6]> {
    if native.stage != HwStage::Cs {
        return None;
    }
    let insns = gfx10::decode(&native.code).ok()?;
    let last_writer = |k: usize, r: u32| (0..k).rev().find(|&j| writes_vgpr(&insns[j], r));
    let lerp_on = |k: usize, r: u32| {
        last_writer(k, r).and_then(|j| match insns[j].words.as_slice() {
            &[w] if w >> 25 == 0x2b => Some((w >> 9) & 0xff),
            _ => None,
        })
    };
    let sampled = |k: usize, r: u32| {
        last_writer(k, r).is_some_and(|j| insns[j].words.first().is_some_and(|w| w >> 26 == 0x3c))
    };
    let mul = |i: &gfx10::Instruction| -> Option<(u32, u32, u32)> {
        let &[w] = i.words.as_slice() else { return None };
        let src0 = w & 0x1ff;
        (i.name() == Some("v_mul_legacy_f32") && w >> 25 == 0x07 && src0 >= 256)
            .then(|| ((w >> 17) & 0xff, (w >> 9) & 0xff, src0 - 256))
    };
    let mut firsts: Vec<(usize, u32, u32, u32)> = Vec::new();
    let mut seconds: Vec<(usize, u32, u32, usize, u32)> = Vec::new();
    for k in 0..insns.len() {
        let Some((d, s1, s0)) = mul(&insns[k]) else {
            continue;
        };
        let pair = [(s0, s1), (s1, s0)];
        if let Some((c, x)) = pair
            .iter()
            .find_map(|&(g, c)| Some((c, lerp_on(k, g).filter(|_| sampled(k, c))?)))
        {
            firsts.push((k, d, c, x));
        } else if let Some((a, j, y)) = pair.iter().find_map(|&(a, h)| {
            let j = last_writer(k, a)?;
            firsts.iter().any(|f| f.0 == j).then_some(())?;
            Some((a, j, lerp_on(k, h)?))
        }) {
            seconds.push((k, d, a, j, y));
        }
    }
    if firsts.len() != 3 || seconds.len() != 3 {
        return None;
    }
    let (x, y) = (firsts[0].3, seconds[0].4);
    if x == y || firsts.iter().any(|f| f.3 != x) || seconds.iter().any(|s| s.4 != y) {
        return None;
    }
    let mut paired: Vec<usize> = seconds.iter().map(|s| s.3).collect();
    paired.sort_unstable();
    paired.dedup();
    if paired.len() != 3 {
        return None;
    }
    const ONE: u32 = 0xf2;
    let op = |vdst: u32, vsrc1: u32| 0x0e00_0000 | (vdst << 17) | (vsrc1 << 9) | ONE;
    let mut out = [(0, 0); 6];
    for (n, (k, d, src)) in firsts
        .iter()
        .map(|&(k, d, c, _)| (k, d, c))
        .chain(seconds.iter().map(|&(k, d, a, _, _)| (k, d, a)))
        .enumerate()
    {
        out[n] = (insns[k].offset, op(d, src));
    }
    Some(out)
}

/// Whether `i` may write VGPR `r` (conservative for memory loads).
fn writes_vgpr(i: &gfx10::Instruction, r: u32) -> bool {
    let Some(&w) = i.words.first() else {
        return false;
    };
    let w1 = i.words.get(1).copied().unwrap_or(0);
    let span = |base: u32, n: u32| (base..base + n).contains(&r);
    if w >> 31 == 0 {
        return match w >> 25 {
            0x3e => false,
            0x3f => (w >> 9) & 0xff != 2 && (w >> 17) & 0xff == r,
            _ => (w >> 17) & 0xff == r,
        };
    }
    match w >> 26 {
        0x35 => (w >> 16) & 0x3ff >= 0x100 && w & 0xff == r,
        0x33 => w & 0xff == r,
        0x32 => (w >> 18) & 0xff == r,
        0x3c => span((w1 >> 8) & 0xff, ((w >> 8) & 0xf).count_ones().max(1)),
        0x38 => span((w1 >> 8) & 0xff, 4),
        0x36 | 0x37 => span(w1 >> 24, 4),
        _ => false,
    }
}

fn gradient_muls(native: &NativeProgram) -> Option<[(usize, u32); 6]> {
    find_postfx_gradient_muls(native).or_else(|| find_grid_gradient_muls(native))
}

/// Depth of field (`LARP_NO_DOF=1`): replaces `v_med3_f32 coc, x, -23.0|0, 23.0`
/// with `v_mov_b32 coc, 0 ; s_nop ; s_nop`.
fn dof_clamps(native: &NativeProgram) -> Vec<(usize, u32)> {
    const MAX: u32 = 0x41b8_0000; // 23.0
    const MIN: u32 = 0xc1b8_0000; // -23.0
    const LITERAL: u32 = 0xff;
    const ZERO: u32 = 0x80; // inline constant 0
    const NOP: u32 = 0xbf80_0000;
    if !matches!(native.stage, HwStage::Ps | HwStage::Cs) {
        return Vec::new();
    }
    let Ok(insns) = gfx10::decode(&native.code) else {
        return Vec::new();
    };
    let mut lows: Vec<u32> = Vec::new();
    let mut out = Vec::new();
    for i in &insns {
        match *i.words.as_slice() {
            // s_mov_b32 s<d>, -23.0
            [w, MIN] if w & 0xff80_ffff == 0xbe80_03ff => lows.push((w >> 16) & 0x7f),
            // v_med3_f32, no abs, clamp or output modifiers
            [w0, w1, MAX] if w0 >> 8 == 0x00d5_5700 && w1 >> 27 == 0 => {
                let (low, high) = ((w1 >> 9) & 0x1ff, (w1 >> 18) & 0x1ff);
                if high == LITERAL && (low == ZERO || lows.contains(&low)) {
                    let mov = 0x7e00_0200 | ((w0 & 0xff) << 17) | ZERO;
                    out.extend([(i.offset, mov), (i.offset + 4, NOP), (i.offset + 8, NOP)]);
                }
            }
            _ => {}
        }
    }
    out
}

/// Every word `strips` changes in `native`: `(byte_offset, replacement_word)`.
#[cfg(test)]
fn patches(native: &NativeProgram, strips: Strips) -> Vec<(usize, u32)> {
    let mut out = Vec::new();
    if strips.vignette {
        out.extend(vignette_branch(native));
    }
    if strips.overlay {
        out.extend(find_postfx_overlay_branch(native));
    }
    if strips.gradient {
        out.extend(gradient_muls(native).into_iter().flatten());
    }
    if strips.dof {
        out.extend(dof_clamps(native));
    }
    out
}

fn apply_patches(native: &mut NativeProgram, edits: &[(usize, u32)]) {
    for &(at, word) in edits {
        native.code[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
}

/// Fast container prefilter: restricts which strip kinds may apply to `container`
/// before decoding GFX10 instructions (skips >99.9% of shaders in ~30 ns).
fn candidate_strips(container: &[u8], asked: Strips) -> Strips {
    const GRID: &[u8] = b"ComputeLuminanceBilateralGrid";
    const DOF: [&[u8]; 5] = [b"CoC", b"DOF", b"Composite", b"TileDownsample", b"Downsample8x8"];
    if !asked.any() {
        return Strips::default();
    }
    let composite = container.len() <= 16_384 && container.windows(9).any(|w| w == b"Composite");
    let grid = asked.gradient && container.len() <= 65_536 && container.windows(GRID.len()).any(|w| w == GRID);
    let dof = asked.dof
        && container.len() <= 16_384
        && DOF.iter().any(|n| container.windows(n.len()).any(|w| w == *n));
    Strips {
        vignette: asked.vignette && composite,
        overlay: asked.overlay && composite,
        gradient: asked.gradient && (composite || grid),
        dof,
    }
}

/// Which of `asked` change something in the program of `container`.
#[cfg(test)]
fn postfx_strips_for(container: &[u8], asked: Strips) -> Strips {
    let cand = candidate_strips(container, asked);
    if !cand.any() {
        return Strips::default();
    }
    let Ok(c) = Container::parse(container) else {
        return Strips::default();
    };
    let Some(dxil) = c.part(larp_shader::FourCC::DXIL) else {
        return Strips::default();
    };
    let Ok(programs) = larp_shader::native_programs(dxil.data) else {
        return Strips::default();
    };
    let has = |find: &dyn Fn(&NativeProgram) -> bool| programs.iter().any(find);
    Strips {
        vignette: cand.vignette && has(&|p| vignette_branch(p).is_some()),
        overlay: cand.overlay && has(&|p| find_postfx_overlay_branch(p).is_some()),
        gradient: cand.gradient && has(&|p| gradient_muls(p).is_some()),
        dof: cand.dof && has(&|p| !dof_clamps(p).is_empty()),
    }
}

/// Mirrors `larp_shader::emit::translate_built` + `translate_structured` using
/// public `larp_shader` entry points so `larp-shader` itself stays untouched.
fn translate_patched(c: &Container, native: &NativeProgram) -> Result<HostShader, ShaderError> {
    let p = larp_shader::spill::build(native)?;
    if native.stage != HwStage::Ps {
        return larp_shader::structure::without_live_quads(|| translate_structured(c, native, &p));
    }
    match translate_structured(c, native, &p) {
        Err(_) if !larp_shader::structure::live_quad_sources(&p).is_empty() => {
            larp_shader::structure::without_live_quads(|| translate_structured(c, native, &p))
        }
        r => r,
    }
}

fn translate_structured(
    c: &Container,
    native: &NativeProgram,
    p: &larp_shader::ir::Program,
) -> Result<HostShader, ShaderError> {
    let st = larp_shader::structure::structure(p);
    let res = larp_shader::resource::track(p, &native.layout, native.stage, st.as_ref().ok())?;
    let io = larp_shader::io::raise(p, native)?;
    let st = st?;
    larp_shader::emit::emit(c, native, p, &st, &io, &res)
}

/// If any requested screen-effect strip matches `container`'s translated
/// program, patches its GFX10 code and translates it on the fly. Returns `None`
/// for every non-matching shader (which then hits the untouched disk cache).
pub(crate) fn translate_if_stripped(
    container: &[u8],
    c: &Container<'_>,
    programs: &[NativeProgram],
) -> Option<Result<HostShader, String>> {
    let cand = candidate_strips(container, asked());
    if !cand.any() {
        return None;
    }
    let native = programs
        .iter()
        .find(|p| matches!(p.stage, HwStage::Vs | HwStage::Ps | HwStage::Cs | HwStage::Ms))?;

    let mut applied = Strips::default();
    let mut edits = Vec::new();
    if cand.vignette
        && let Some(edit) = vignette_branch(native)
    {
        applied.vignette = true;
        edits.push(edit);
    }
    if cand.overlay
        && let Some(edit) = find_postfx_overlay_branch(native)
    {
        applied.overlay = true;
        edits.push(edit);
    }
    if cand.gradient
        && let Some(muls) = gradient_muls(native)
    {
        applied.gradient = true;
        edits.extend(muls);
    }
    if cand.dof {
        let clamps = dof_clamps(native);
        if !clamps.is_empty() {
            applied.dof = true;
            edits.extend(clamps);
        }
    }
    if edits.is_empty() {
        return None;
    }

    let mut patched = native.clone();
    apply_patches(&mut patched, &edits);
    let res = translate_patched(c, &patched).map_err(|e| e.to_string());
    match &res {
        Ok(_) => {
            let n = PATCHED_COUNT.fetch_add(1, Relaxed) + 1;
            tracing::info!(
                count = n,
                stage = ?patched.stage,
                words = edits.len(),
                vignette = applied.vignette,
                dark_edges = applied.gradient,
                overlay = applied.overlay,
                dof = applied.dof,
                "postfx: stripped shader translated"
            );
        }
        Err(e) => {
            tracing::warn!(
                stage = ?patched.stage,
                error = %e,
                "postfx: stripped shader failed to translate; falling back to unpatched"
            );
        }
    }
    Some(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENDPGM: u32 = 0xbf81_0000;
    const NOP: u32 = 0xbf80_0000;
    const WAIT: u32 = 0xbf8c_0000;
    const SCC1: u32 = 0xbf85_0000;
    const VIGNETTE: Strips = Strips { vignette: true, overlay: false, gradient: false, dof: false };
    const OVERLAY: Strips = Strips { vignette: false, overlay: true, gradient: false, dof: false };
    const GRADIENT: Strips = Strips { vignette: false, overlay: false, gradient: true, dof: false };
    const DOF: Strips = Strips { vignette: false, overlay: false, gradient: false, dof: true };

    fn program(stage: HwStage, words: &[u32]) -> NativeProgram {
        NativeProgram {
            stage,
            wave64: true,
            vgprs: 64,
            layout: Vec::new(),
            used: Vec::new(),
            io: Default::default(),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        }
    }

    /// `s_buffer_load_dwordx4` (op 10) or `x16` (op 12) into `s[sdata..]`.
    fn load(op: u32, sdata: u32, offset: u32) -> [u32; 2] {
        [0xf400_0000 | op << 18 | sdata << 6, 0xfa00_0000 | offset]
    }

    fn guarded(offset: u32, skip: u32) -> NativeProgram {
        let mut words = load(10, 8, offset).to_vec();
        words.extend([WAIT, 0xbf06_800b, SCC1 | skip]);
        words.resize(words.len() + skip as usize, NOP);
        words.push(ENDPGM);
        program(HwStage::Ps, &words)
    }

    fn vop2(op: u32, vdst: u32, src0: u32, vsrc1: u32) -> u32 {
        op << 25 | vdst << 17 | vsrc1 << 9 | (256 + src0)
    }

    fn composite() -> NativeProgram {
        let mut words = load(12, 16, 0x290).to_vec();
        words.extend(load(12, 32, 0x2d0));
        words.push(WAIT);
        for c in 0..3 {
            words.push(vop2(43, 10 + c, 20, 5));
            words.push(vop2(43, 13 + c, 21, 4));
        }
        for c in 0..3 {
            words.push(vop2(7, 30 + c, 10 + c, c));
            words.push(vop2(7, 33 + c, 30 + c, 13 + c));
        }
        words.extend([SCC1, ENDPGM]);
        program(HwStage::Ps, &words)
    }

    fn grid() -> NativeProgram {
        let mut words = vec![0xf080_0708, 0x0000_0008, WAIT];
        for c in 0..3 {
            words.push(vop2(43, 10 + c, 20, 40));
            words.push(vop2(43, 13 + c, 21, 41));
        }
        for c in 0..3 {
            words.push(vop2(7, 30 + c, 10 + c, c));
            words.push(vop2(7, 33 + c, 30 + c, 13 + c));
        }
        words.push(ENDPGM);
        program(HwStage::Cs, &words)
    }

    fn names(p: &NativeProgram, at: &[(usize, u32)]) -> Vec<&'static str> {
        let insns = gfx10::decode(&p.code).unwrap();
        at.iter()
            .map(|&(a, _)| insns.iter().find(|i| i.offset == a).unwrap().name().unwrap())
            .collect()
    }

    #[test]
    fn the_circle_of_confusion_clamps_become_zero() {
        let words = [
            0xbe88_03ff, 0xc1b8_0000,
            0xd557_0001, 0x03fc_1102, 0x41b8_0000,
            0xd557_0007, 0x03fd_0107, 0x41b8_0000,
            0xd557_0002, 0x03fc_1302, 0x41b8_0000,
            ENDPGM,
        ];
        let mut p = program(HwStage::Ps, &words);
        let found = patches(&p, DOF);
        assert_eq!(
            found,
            [
                (8, 0x7e02_0280),
                (12, NOP),
                (16, NOP),
                (20, 0x7e0e_0280),
                (24, NOP),
                (28, NOP)
            ]
        );
        assert!(patches(&p, VIGNETTE).is_empty());
        apply_patches(&mut p, &found);
        assert_eq!(names(&p, &[found[0], found[3]]), ["v_mov_b32"; 2]);
    }

    #[test]
    fn the_vignette_guard_becomes_a_branch_only_when_asked() {
        let mut p = guarded(544, 83);
        let original = p.code.clone();
        assert!(patches(&p, Strips::default()).is_empty());
        assert!(patches(&p, OVERLAY).is_empty());
        assert_eq!(p.code, original);
        let found = patches(&p, VIGNETTE);
        apply_patches(&mut p, &found);
        assert_eq!(p.code[16..20], ALWAYS.to_le_bytes());
        assert_eq!(p.code[..16], original[..16]);
        assert_eq!(p.code[20..], original[20..]);
        assert_eq!(gfx10::decode(&p.code).unwrap()[3].name(), Some("s_branch"));
        assert!(patches(&guarded(540, 83), VIGNETTE).is_empty());
    }

    #[test]
    fn the_overlay_blend_is_branched_over() {
        let p = guarded(1152, 7);
        assert_eq!(patches(&p, OVERLAY), [(16, 0xbf82_0007)]);
        assert!(patches(&p, VIGNETTE).is_empty());
        assert!(patches(&guarded(1156, 7), OVERLAY).is_empty());
    }

    #[test]
    fn the_gradient_multiplies_become_multiplies_by_one() {
        for mut p in [composite(), grid()] {
            let found = patches(&p, GRADIENT);
            assert_eq!(found.len(), 6);
            assert_eq!(names(&p, &found), ["v_mul_legacy_f32"; 6]);
            assert!(found.iter().all(|&(_, w)| w & 0x1ff == 0xf2));
            let sources: Vec<u32> = found.iter().map(|&(_, w)| (w >> 9) & 0xff).collect();
            assert_eq!(sources, [0, 1, 2, 30, 31, 32]);
            apply_patches(&mut p, &found);
            assert_eq!(names(&p, &found), ["v_mul_legacy_f32"; 6]);
        }
    }

    #[test]
    fn a_gradient_short_of_three_channels_is_left_alone() {
        let mut p = grid();
        let last = p.code.len() - 8;
        p.code[last..last + 4].copy_from_slice(&NOP.to_le_bytes());
        assert!(patches(&p, GRADIENT).is_empty());
    }

    #[test]
    fn nothing_is_stripped_from_what_is_no_container() {
        let all = Strips { vignette: true, overlay: true, gradient: true, dof: true };
        assert_eq!(postfx_strips_for(b"Composite", all), Strips::default());
        assert_eq!(
            postfx_strips_for(b"ComputeLuminanceBilateralGrid", all),
            Strips::default()
        );
    }
}
