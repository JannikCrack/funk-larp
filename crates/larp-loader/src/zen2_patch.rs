//! Static load-time Zen 2 → Intel x86-64 binary patcher for
//! `game_scarlett_master.exe` `1.0.2.1` on CPUs lacking AMD `CLZERO` and
//! `MONITORX`/`MWAITX` (such as Intel Arrow Lake / Core Ultra 7 265KF).
//!
//! Without this, every invocation of GTA VI's 56 KB object-zeroing function
//! (`+0x4e8aa70..+0x4e8abc0`, containing 10 `clzero` loops — 4 of which are
//! missed by `console_insn`'s `ZeroLoop` matcher and fault once per 64 B line)
//! and every iteration of its thread spin-wait (`+0x4fb0bd7..+0x4fb0d52`,
//! 4 `monitorx`/`mwaitx` sites) raises Windows `#UD` kernel exceptions.
//!
//! Every patch site is byte-verified before any write. On CPUs with native
//! hardware support (`CLZERO` / `MWAITX` via CPUID), the corresponding group
//! is skipped automatically. Opt-out via `LARP_PATCH_ZEN2=0`.
//!
//! Also redirects the 19 SSE4a `insertq` sites (immediate forms) to native
//! stubs on hosts without SSE4a; register-form `insertq`/`extrq` and any
//! site not byte-verified stay with `console_insn`'s `#UD` emulation.

/// What happened when patching a Zen 2 instruction group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub host_has_clzero: bool,
    pub host_has_mwaitx: bool,
    pub clzero_patched: usize,
    pub wait_patched: usize,
    pub mismatched: usize,
    /// Host has AMD SSE4a (`insertq`/`extrq`) natively.
    pub host_has_sse4a: bool,
    /// `insertq` sites redirected to native stubs.
    pub insertq_patched: usize,
}

#[derive(Clone, Copy)]
enum ClzeroKind {
    /// 12-byte loop: `clzero ; add rax, 0x40 ; cmp rax, <lim> ; jb -12`.
    Standard { cmp: [u8; 3] },
    /// 15-byte loop: `mov rax, <cur> ; add <cur>, 0x40 ; clzero ; cmp <cur>, <lim> ; jb -15`.
    PreInc { mov_rax: [u8; 3], add_cur: [u8; 4], cmp: [u8; 3] },
}

struct ClzeroSite {
    rva: usize,
    expected: &'static [u8],
    kind: ClzeroKind,
}

/// All 10 verified `clzero` loops inside `game_scarlett_master.exe` `1.0.2.1`
/// (`+0x4e8aa70..+0x4e8abc0`).
const CLZERO_SITES: &[ClzeroSite] = &[
    // 6 standard fast/wrap loops (`clzero; add rax, 0x40; cmp rax, reg; jb -12`).
    ClzeroSite {
        rva: 0x4e8_aa70,
        expected: &[0x0f, 0x01, 0xfc, 0x48, 0x83, 0xc0, 0x40, 0x4c, 0x39, 0xd0, 0x72, 0xf4],
        kind: ClzeroKind::Standard { cmp: [0x4c, 0x39, 0xd0] },
    },
    ClzeroSite {
        rva: 0x4e8_aa90,
        expected: &[0x0f, 0x01, 0xfc, 0x48, 0x83, 0xc0, 0x40, 0x4c, 0x39, 0xd0, 0x72, 0xf4],
        kind: ClzeroKind::Standard { cmp: [0x4c, 0x39, 0xd0] },
    },
    ClzeroSite {
        rva: 0x4e8_aab0,
        expected: &[0x0f, 0x01, 0xfc, 0x48, 0x83, 0xc0, 0x40, 0x4c, 0x39, 0xc8, 0x72, 0xf4],
        kind: ClzeroKind::Standard { cmp: [0x4c, 0x39, 0xc8] },
    },
    ClzeroSite {
        rva: 0x4e8_aad0,
        expected: &[0x0f, 0x01, 0xfc, 0x48, 0x83, 0xc0, 0x40, 0x4c, 0x39, 0xc0, 0x72, 0xf4],
        kind: ClzeroKind::Standard { cmp: [0x4c, 0x39, 0xc0] },
    },
    ClzeroSite {
        rva: 0x4e8_aaf0,
        expected: &[0x0f, 0x01, 0xfc, 0x48, 0x83, 0xc0, 0x40, 0x48, 0x39, 0xd0, 0x72, 0xf4],
        kind: ClzeroKind::Standard { cmp: [0x48, 0x39, 0xd0] },
    },
    ClzeroSite {
        rva: 0x4e8_ab2d,
        expected: &[0x0f, 0x01, 0xfc, 0x48, 0x83, 0xc0, 0x40, 0x4c, 0x39, 0xd0, 0x72, 0xf4],
        kind: ClzeroKind::Standard { cmp: [0x4c, 0x39, 0xd0] },
    },
    // 4 pre-increment loops missed by `console_insn::ZeroLoop` (`mov rax, cur; add cur, 0x40; clzero; cmp cur, lim; jb -15`).
    ClzeroSite {
        rva: 0x4e8_ab4c,
        expected: &[0x4c, 0x89, 0xd0, 0x49, 0x83, 0xc2, 0x40, 0x0f, 0x01, 0xfc, 0x4d, 0x39, 0xda, 0x72, 0xf1],
        kind: ClzeroKind::PreInc {
            mov_rax: [0x4c, 0x89, 0xd0],
            add_cur: [0x49, 0x83, 0xc2, 0x40],
            cmp: [0x4d, 0x39, 0xda],
        },
    },
    ClzeroSite {
        rva: 0x4e8_ab6b,
        expected: &[0x4c, 0x89, 0xc8, 0x49, 0x83, 0xc1, 0x40, 0x0f, 0x01, 0xfc, 0x4d, 0x39, 0xd1, 0x72, 0xf1],
        kind: ClzeroKind::PreInc {
            mov_rax: [0x4c, 0x89, 0xc8],
            add_cur: [0x49, 0x83, 0xc1, 0x40],
            cmp: [0x4d, 0x39, 0xd1],
        },
    },
    ClzeroSite {
        rva: 0x4e8_ab8a,
        expected: &[0x4c, 0x89, 0xc0, 0x49, 0x83, 0xc0, 0x40, 0x0f, 0x01, 0xfc, 0x4d, 0x39, 0xc8, 0x72, 0xf1],
        kind: ClzeroKind::PreInc {
            mov_rax: [0x4c, 0x89, 0xc0],
            add_cur: [0x49, 0x83, 0xc0, 0x40],
            cmp: [0x4d, 0x39, 0xc8],
        },
    },
    ClzeroSite {
        rva: 0x4e8_abad,
        expected: &[0x48, 0x89, 0xd0, 0x48, 0x83, 0xc2, 0x40, 0x0f, 0x01, 0xfc, 0x4c, 0x39, 0xc2, 0x72, 0xf1],
        kind: ClzeroKind::PreInc {
            mov_rax: [0x48, 0x89, 0xd0],
            add_cur: [0x48, 0x83, 0xc2, 0x40],
            cmp: [0x4c, 0x39, 0xc2],
        },
    },
];

struct WaitSite {
    /// Start of the byte-verified context window.
    window_rva: usize,
    expected: &'static [u8],
    /// Offset of the 3-byte `monitorx`/`mwaitx` instruction inside `expected`.
    patch_offset: usize,
    replacement: [u8; 3],
}

/// All 4 verified `monitorx`/`mwaitx` spin-wait sites in `1.0.2.1`.
/// - `monitorx` (`0F 01 FA`) -> 3-byte canonical `nop` (`0F 1F 00`)
/// - `mwaitx` (`0F 01 FB`) -> `nop ; pause` (`90 F3 90`)
const WAIT_SITES: &[WaitSite] = &[
    WaitSite {
        window_rva: 0x4fb_0bd3,
        expected: &[0x31, 0xc9, 0x31, 0xd2, 0x0f, 0x01, 0xfa, 0x48, 0x8b, 0x17],
        patch_offset: 4,
        replacement: [0x0f, 0x1f, 0x00],
    },
    WaitSite {
        window_rva: 0x4fb_0bf9,
        expected: &[0xb9, 0x02, 0x00, 0x00, 0x00, 0x31, 0xc0, 0x0f, 0x01, 0xfb, 0x48, 0x8b, 0x17],
        patch_offset: 7,
        replacement: [0x90, 0xf3, 0x90],
    },
    WaitSite {
        window_rva: 0x4fb_0d1d,
        expected: &[0x31, 0xc9, 0x31, 0xd2, 0x0f, 0x01, 0xfa, 0x48, 0x8b, 0x17],
        patch_offset: 4,
        replacement: [0x0f, 0x1f, 0x00],
    },
    WaitSite {
        window_rva: 0x4fb_0d4b,
        expected: &[0xb9, 0x02, 0x00, 0x00, 0x00, 0x31, 0xc0, 0x0f, 0x01, 0xfb, 0x48, 0x8b, 0x17],
        patch_offset: 7,
        replacement: [0x90, 0xf3, 0x90],
    },
];

/// Probes CPUID extended leaves for native `CLZERO` and `MWAITX` support.
pub fn host_features() -> (bool, bool) {
    #[cfg(target_arch = "x86_64")]
    {
        let max_ext = std::arch::x86_64::__cpuid(0x8000_0000).eax;
        let has_mwaitx = max_ext >= 0x8000_0001
            && (std::arch::x86_64::__cpuid(0x8000_0001).ecx & (1 << 29)) != 0;
        let has_clzero = max_ext >= 0x8000_0008
            && (std::arch::x86_64::__cpuid(0x8000_0008).ebx & (1 << 0)) != 0;
        (has_clzero, has_mwaitx)
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        (true, true)
    }
}

/// Emits a self-contained x86-64 zeroing loop at `stub_va` returning to
/// `return_va`. Preserves every register other than the loop's own cursor/rax
/// and preserves `RFLAGS` from the final `cmp` (neither `pop` nor `jmp`
/// modifies flags). Aligns each 64-byte line identically to Zen 2 `clzero`.
fn build_clzero_stub(stub_va: usize, return_va: usize, kind: ClzeroKind) -> Option<Vec<u8>> {
    let mut code = Vec::with_capacity(72);
    // Prologue: save rbx, rsi (16B keeps rsp aligned); rbx = 0.
    code.extend([0x53, 0x56, 0x31, 0xdb]);
    let loop_start = code.len();
    if let ClzeroKind::PreInc { mov_rax, add_cur, .. } = kind {
        code.extend(mov_rax);
        code.extend(add_cur);
    }
    // mov rsi, rax ; and rsi, -64 (exact 64-byte cache-line alignment of clzero)
    code.extend([0x48, 0x89, 0xc6, 0x48, 0x83, 0xe6, 0xc0]);
    // 8 x 8-byte zero stores = 64 bytes (coalesced by Lion Cove's dual 256-bit store ports)
    code.extend([0x48, 0x89, 0x1e]); // mov [rsi], rbx
    for off in (8u8..=56u8).step_by(8) {
        code.extend([0x48, 0x89, 0x5e, off]); // mov [rsi + off], rbx
    }
    match kind {
        ClzeroKind::Standard { cmp } => {
            code.extend([0x48, 0x83, 0xc0, 0x40]); // add rax, 0x40
            code.extend(cmp);
        }
        ClzeroKind::PreInc { cmp, .. } => {
            code.extend(cmp);
        }
    }
    // jb .loop_start
    let rel_loop = i8::try_from(loop_start as isize - (code.len() as isize + 2)).ok()?;
    code.extend([0x72, rel_loop as u8]);
    // Epilogue: pop rsi ; pop rbx ; jmp rel32 return_va (RFLAGS untouched!)
    code.extend([0x5e, 0x5b, 0xe9]);
    let jmp_end = stub_va + code.len() + 4;
    let rel_ret = i32::try_from(return_va as i64 - jmp_end as i64).ok()?;
    code.extend(rel_ret.to_le_bytes());
    Some(code)
}

/// Applies all verified Zen 2 static patches on the mapped title image of
/// `size` bytes at `base` before any title thread starts.
///
/// # Safety
/// The image stays mapped and readable, and no title thread executes its code
/// until this returns.
#[cfg(windows)]
pub unsafe fn apply(base: usize, size: usize) -> Report {
    let (host_has_clzero, host_has_mwaitx) = host_features();
    // SAFETY: forwarded from caller.
    let mut report =
        unsafe { apply_forced(base, size, !host_has_clzero, !host_has_mwaitx, host_has_clzero, host_has_mwaitx) };
    let host_has_sse4a = host_has_sse4a();
    report.host_has_sse4a = host_has_sse4a;
    if !host_has_sse4a {
        // SAFETY: forwarded from caller.
        let (patched, mismatched) = unsafe { apply_insertq(base, size) };
        report.insertq_patched = patched;
        report.mismatched += mismatched;
    }
    report
}

#[cfg(windows)]
unsafe fn apply_forced(
    base: usize,
    size: usize,
    patch_clzero: bool,
    patch_wait: bool,
    host_has_clzero: bool,
    host_has_mwaitx: bool,
) -> Report {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut report = Report {
        host_has_clzero,
        host_has_mwaitx,
        clzero_patched: 0,
        wait_patched: 0,
        mismatched: 0,
        host_has_sse4a: true,
        insertq_patched: 0,
    };

    // SAFETY: the caller's mapped, readable image.
    let image = unsafe { std::slice::from_raw_parts(base as *const u8, size) };

    if patch_clzero {
        let matched: Vec<&ClzeroSite> = CLZERO_SITES
            .iter()
            .filter(|s| image.get(s.rva..s.rva.saturating_add(s.expected.len())) == Some(s.expected))
            .collect();
        report.mismatched += CLZERO_SITES.len() - matched.len();

        if !matched.is_empty()
            && let Ok(stub_page) = crate::tls::near(base, size)
        {
            let mut cursor = 0usize;
            let mut staged: Vec<(&ClzeroSite, usize)> = Vec::with_capacity(matched.len());
            for site in matched {
                // 16-byte align each stub entry for clean instruction fetch.
                cursor = cursor.next_multiple_of(16);
                let stub_va = stub_page as usize + cursor;
                let site_va = base + site.rva;
                let return_va = site_va + site.expected.len();
                let Some(code) = build_clzero_stub(stub_va, return_va, site.kind) else {
                    continue;
                };
                if cursor + code.len() > 4096 {
                    break;
                }
                if i32::try_from(stub_va as i64 - (site_va as i64 + 5)).is_err() {
                    continue;
                }
                // SAFETY: fresh PAGE_READWRITE page from `crate::tls::near`.
                unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), stub_page.add(cursor), code.len()) };
                staged.push((site, stub_va));
                cursor += code.len();
            }

            let mut old_stub = 0;
            // Mark stub page W^X PAGE_EXECUTE_READ before redirecting any site.
            if !staged.is_empty()
                // SAFETY: 4096-byte page owned by us.
                && unsafe { VirtualProtect(stub_page.cast(), 4096, PAGE_EXECUTE_READ, &mut old_stub) } != 0
            {
                // SAFETY: flushes freshly written executable stubs.
                unsafe { FlushInstructionCache(GetCurrentProcess(), stub_page.cast(), cursor) };
                for (site, stub_va) in staged {
                    let site_va = base + site.rva;
                    let Ok(rel) = i32::try_from(stub_va as i64 - (site_va as i64 + 5)) else {
                        continue;
                    };
                    let mut patch = vec![0x90u8; site.expected.len()];
                    patch[0] = 0xe9;
                    patch[1..5].copy_from_slice(&rel.to_le_bytes());
                    let mut old = 0;
                    // SAFETY: byte-verified code site inside the mapped image; no title thread runs yet.
                    if unsafe { VirtualProtect(site_va as *const _, patch.len(), PAGE_EXECUTE_READWRITE, &mut old) } != 0
                    {
                        unsafe {
                            std::ptr::copy_nonoverlapping(patch.as_ptr(), site_va as *mut u8, patch.len());
                            VirtualProtect(site_va as *const _, patch.len(), old, &mut old);
                            FlushInstructionCache(GetCurrentProcess(), site_va as *const _, patch.len());
                        }
                        report.clzero_patched += 1;
                    }
                }
            }
        }
    }

    if patch_wait {
        for site in WAIT_SITES {
            if image.get(site.window_rva..site.window_rva.saturating_add(site.expected.len())) != Some(site.expected) {
                report.mismatched += 1;
                continue;
            }
            let at = base + site.window_rva + site.patch_offset;
            let mut old = 0;
            // SAFETY: byte-verified 3-byte instruction inside the mapped image; no title thread runs yet.
            if unsafe { VirtualProtect(at as *const _, 3, PAGE_EXECUTE_READWRITE, &mut old) } != 0 {
                unsafe {
                    std::ptr::copy_nonoverlapping(site.replacement.as_ptr(), at as *mut u8, 3);
                    VirtualProtect(at as *const _, 3, old, &mut old);
                    FlushInstructionCache(GetCurrentProcess(), at as *const _, 3);
                }
                report.wait_patched += 1;
            }
        }
    }

    report
}

/// All 19 SSE4a `insertq xmm, xmm, len, idx` sites in `1.0.2.1` (found by a
/// linear iced-x86 scan of `.text`; all immediate forms, 6 or 7 bytes, so a
/// 5-byte `jmp rel32` fits in place). One run on the 265KF trapped these
/// 2,000 to 8,000 times a second through `console_insn` (`#UD` + VEH each).
const INSERTQ_SITES: &[(usize, &[u8])] = &[
    (0x027_c8f2, &[0xf2, 0x44, 0x0f, 0x78, 0xcf, 0x08, 0x00]),
    (0x027_e9f1, &[0xf2, 0x44, 0x0f, 0x78, 0xc7, 0x18, 0x00]),
    (0x02e_7ff1, &[0xf2, 0x0f, 0x78, 0xc1, 0x10, 0x10]),
    (0x07f_1ac9, &[0xf2, 0x45, 0x0f, 0x78, 0xdc, 0x10, 0x10]),
    (0x07f_1b29, &[0xf2, 0x0f, 0x78, 0xe3, 0x10, 0x10]),
    (0x07f_1b38, &[0xf2, 0x0f, 0x78, 0xeb, 0x10, 0x10]),
    (0x07f_1b44, &[0xf2, 0x0f, 0x78, 0xf3, 0x10, 0x10]),
    (0x0f7_5fb3, &[0xf2, 0x45, 0x0f, 0x78, 0xf5, 0x10, 0x10]),
    (0x0f7_62b7, &[0xf2, 0x45, 0x0f, 0x78, 0xf5, 0x10, 0x10]),
    (0x0f7_65b5, &[0xf2, 0x45, 0x0f, 0x78, 0xf5, 0x10, 0x10]),
    (0x0f7_68b0, &[0xf2, 0x45, 0x0f, 0x78, 0xf5, 0x10, 0x10]),
    (0x269_dcb2, &[0xf2, 0x0f, 0x78, 0xe5, 0x10, 0x30]),
    (0x32b_c150, &[0xf2, 0x0f, 0x78, 0xc2, 0x10, 0x10]),
    (0x43d_440e, &[0xf2, 0x0f, 0x78, 0xc0, 0x08, 0x08]),
    (0x43d_491b, &[0xf2, 0x0f, 0x78, 0xc0, 0x08, 0x08]),
    (0x455_bac7, &[0xf2, 0x0f, 0x78, 0xc9, 0x08, 0x10]),
    (0x508_4782, &[0xf2, 0x0f, 0x78, 0xc0, 0x08, 0x18]),
    (0x546_d4a2, &[0xf2, 0x0f, 0x78, 0xc0, 0x08, 0x18]),
    (0x55b_1811, &[0xf2, 0x0f, 0x78, 0xc9, 0x08, 0x18]),
];

/// Probes CPUID for AMD SSE4a (`insertq`/`extrq`): leaf `0x8000_0001` ECX bit 6.
pub fn host_has_sse4a() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let max_ext = std::arch::x86_64::__cpuid(0x8000_0000).eax;
        max_ext >= 0x8000_0001 && (std::arch::x86_64::__cpuid(0x8000_0001).ecx & (1 << 6)) != 0
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        true
    }
}

/// Decodes `F2 [REX] 0F 78 /r(mod=11) len idx` into `(dst, src, len, idx)`.
fn parse_insertq(b: &[u8]) -> Option<(u8, u8, u8, u8)> {
    let (rex, rest) = match b {
        [0xf2, rex @ 0x40..=0x4f, rest @ ..] => (*rex, rest),
        [0xf2, rest @ ..] => (0x40, rest),
        _ => return None,
    };
    let [0x0f, 0x78, modrm, len, idx] = *rest else { return None };
    if modrm >> 6 != 3 || rex & 0x0a != 0 {
        return None; // register form only; no REX.W/REX.X
    }
    let dst = ((modrm >> 3) & 7) | if rex & 4 != 0 { 8 } else { 0 };
    let src = (modrm & 7) | if rex & 1 != 0 { 8 } else { 0 };
    // Only fields whose mask fits a sign-extended imm32 and stay inside 64 bits.
    if !(1..=31).contains(&len) || u32::from(len) + u32::from(idx) > 64 {
        return None;
    }
    Some((dst, src, len, idx))
}

/// A native stub doing what `insertq xmm_dst, xmm_src, len, idx` does as
/// `console_insn` emulates it (low quadword's field replaced, high quadword
/// zeroed), then `jmp return_va`. Saves and restores `rax`, `rcx` and RFLAGS;
/// legacy-SSE `movq` encodings leave the YMM upper halves as `insertq` did.
fn build_insertq_stub(stub_va: usize, return_va: usize, dst: u8, src: u8, len: u8, idx: u8) -> Option<Vec<u8>> {
    let rex = |xmm: u8| 0x48 | if xmm >= 8 { 0x04 } else { 0 };
    let modrm = |xmm: u8, gpr: u8| 0xc0 | ((xmm & 7) << 3) | gpr;
    let mask = (1u32 << len) - 1;
    let mut c = Vec::with_capacity(64);
    c.extend([0x50, 0x51, 0x9c]); // push rax ; push rcx ; pushfq
    c.extend([0x66, rex(src), 0x0f, 0x7e, modrm(src, 0)]); // movq rax, xmm_src
    c.extend([0x66, rex(dst), 0x0f, 0x7e, modrm(dst, 1)]); // movq rcx, xmm_dst
    c.extend([0x48, 0x25]); // and rax, mask
    c.extend(mask.to_le_bytes());
    if idx != 0 {
        c.extend([0x48, 0xc1, 0xc9, idx]); // ror rcx, idx
    }
    c.extend([0x48, 0x81, 0xe1]); // and rcx, ~mask (sign-extended)
    c.extend((!mask).to_le_bytes());
    c.extend([0x48, 0x09, 0xc1]); // or rcx, rax
    if idx != 0 {
        c.extend([0x48, 0xc1, 0xc1, idx]); // rol rcx, idx
    }
    c.extend([0x66, rex(dst), 0x0f, 0x6e, modrm(dst, 1)]); // movq xmm_dst, rcx (high quadword = 0)
    c.extend([0x9d, 0x59, 0x58, 0xe9]); // popfq ; pop rcx ; pop rax ; jmp rel32
    let rel = i32::try_from(return_va as i64 - (stub_va + c.len() + 4) as i64).ok()?;
    c.extend(rel.to_le_bytes());
    Some(c)
}

/// Redirects every byte-verified [`INSERTQ_SITES`] entry to a native stub on
/// a page near the image. Returns `(patched, mismatched)`.
///
/// # Safety
/// As [`apply`].
#[cfg(windows)]
unsafe fn apply_insertq(base: usize, size: usize) -> (usize, usize) {
    // SAFETY: forwarded.
    unsafe { apply_insertq_sites(base, size, INSERTQ_SITES) }
}

#[cfg(windows)]
unsafe fn apply_insertq_sites(base: usize, size: usize, sites: &[(usize, &[u8])]) -> (usize, usize) {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    // SAFETY: the caller's mapped, readable image.
    let image = unsafe { std::slice::from_raw_parts(base as *const u8, size) };
    let mut mismatched = 0;
    let matched: Vec<(usize, usize, (u8, u8, u8, u8))> = sites
        .iter()
        .filter_map(|&(rva, expected)| {
            let ok = image.get(rva..rva.saturating_add(expected.len())) == Some(expected);
            match (ok, parse_insertq(expected)) {
                (true, Some(ops)) if expected.len() >= 5 => Some((rva, expected.len(), ops)),
                _ => {
                    mismatched += 1;
                    None
                }
            }
        })
        .collect();
    if matched.is_empty() {
        return (0, mismatched);
    }
    let Ok(page) = crate::tls::near(base, size) else {
        return (0, mismatched);
    };
    let mut cursor = 0usize;
    let mut staged = Vec::with_capacity(matched.len());
    for (rva, len, (dst, src, flen, idx)) in matched {
        cursor = cursor.next_multiple_of(16);
        let stub_va = page as usize + cursor;
        let site_va = base + rva;
        let Some(code) = build_insertq_stub(stub_va, site_va + len, dst, src, flen, idx) else {
            continue;
        };
        if cursor + code.len() > 4096 || i32::try_from(stub_va as i64 - (site_va as i64 + 5)).is_err() {
            continue;
        }
        // SAFETY: our fresh writable page.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), page.add(cursor), code.len()) };
        staged.push((site_va, len, stub_va));
        cursor += code.len();
    }
    let mut old = 0;
    // SAFETY: the page is ours; made executable before any site jumps to it.
    if staged.is_empty() || unsafe { VirtualProtect(page.cast(), 4096, PAGE_EXECUTE_READ, &mut old) } == 0 {
        return (0, mismatched);
    }
    // SAFETY: as above.
    unsafe { FlushInstructionCache(GetCurrentProcess(), page.cast(), cursor) };
    let mut patched = 0;
    for (site_va, len, stub_va) in staged {
        let rel = (stub_va as i64 - (site_va as i64 + 5)) as i32;
        let mut patch = vec![0x90u8; len];
        patch[0] = 0xe9;
        patch[1..5].copy_from_slice(&rel.to_le_bytes());
        let mut old = 0;
        // SAFETY: a byte-verified whole instruction in the mapped image; no title thread runs yet.
        unsafe {
            if VirtualProtect(site_va as *const _, len, PAGE_EXECUTE_READWRITE, &mut old) != 0 {
                std::ptr::copy_nonoverlapping(patch.as_ptr(), site_va as *mut u8, len);
                VirtualProtect(site_va as *const _, len, old, &mut old);
                FlushInstructionCache(GetCurrentProcess(), site_va as *const _, len);
                patched += 1;
            }
        }
    }
    (patched, mismatched)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_insertq_site_parses() {
        for &(rva, bytes) in INSERTQ_SITES {
            assert!(parse_insertq(bytes).is_some(), "site {rva:#x}");
        }
        assert_eq!(parse_insertq(&[0xf2, 0x44, 0x0f, 0x78, 0xcf, 0x08, 0x00]), Some((9, 7, 8, 0)));
        assert_eq!(parse_insertq(&[0xf2, 0x45, 0x0f, 0x78, 0xdc, 0x10, 0x10]), Some((11, 12, 16, 16)));
        assert_eq!(parse_insertq(&[0xf2, 0x0f, 0x78, 0xe5, 0x10, 0x30]), Some((4, 5, 16, 48)));
        // Memory form and REX.W refused.
        assert_eq!(parse_insertq(&[0xf2, 0x0f, 0x78, 0x00, 0x10, 0x10]), None);
        assert_eq!(parse_insertq(&[0xf2, 0x48, 0x0f, 0x78, 0xc1, 0x10, 0x10]), None);
    }

    /// Runs each distinct site shape's stub on real registers and compares
    /// with `insertq` as `console_insn` emulates it.
    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn insertq_stubs_match_emulation() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
        };
        fn reference(dst: u64, src: u64, len: u8, idx: u8) -> u64 {
            let mask = (1u64 << len) - 1;
            (dst & !(mask << idx)) | ((src & mask) << idx)
        }
        let mut shapes: Vec<(u8, u8, u8, u8)> = INSERTQ_SITES.iter().filter_map(|s| parse_insertq(s.1)).collect();
        shapes.sort();
        shapes.dedup();
        // SAFETY: a fresh RWX test page, freed before returning; the code
        // written is a wrapper that loads xmm registers from memory, runs the
        // stub and stores them back.
        unsafe {
            let page = VirtualAlloc(std::ptr::null(), 4096, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) as *mut u8;
            assert!(!page.is_null());
            for (dst, src, len, idx) in shapes {
                // Wrapper (rcx = 32-byte buffer: [dst lo, dst hi, src lo, src hi]):
                //   push rbx; mov rbx, rcx
                //   movdqu xmm_dst, [rbx]; movdqu xmm_src, [rbx+16]   (dst loaded last when equal)
                //   <jmp stub> ; (stub returns here)
                //   movdqu [rbx], xmm_dst ; pop rbx ; ret
                let rexr = |x: u8| if x >= 8 { Some(0x44u8) } else { None };
                let load = |x: u8, disp: u8| {
                    let mut v = vec![0xf3];
                    v.extend(rexr(x));
                    v.extend([0x0f, 0x6f, 0x43 | ((x & 7) << 3), disp]);
                    v
                };
                let mut w = vec![0x53, 0x48, 0x89, 0xcb];
                w.extend(load(src, 16));
                w.extend(load(dst, 0));
                let site = w.len();
                w.extend([0xe9, 0, 0, 0, 0]);
                let ret_at = w.len();
                let mut store = vec![0xf3];
                store.extend(rexr(dst));
                store.extend([0x0f, 0x7f, 0x03 | ((dst & 7) << 3)]);
                w.extend(store);
                w.extend([0x5b, 0xc3]);
                // Save/restore xmm6..xmm15 around the whole thing in a prologue/epilogue.
                let mut pro = vec![0x48, 0x81, 0xec, 0xa8, 0, 0, 0]; // sub rsp, 0xa8
                let mut epi = Vec::new();
                let mut saved: Vec<u8> = [dst, src].into_iter().filter(|&x| x >= 6).collect();
                saved.dedup();
                for (i, x) in saved.into_iter().enumerate() {
                    let off = (i * 16) as u8;
                    let mut s = vec![0xf3];
                    s.extend(rexr(x));
                    s.extend([0x0f, 0x7f, 0x44 | ((x & 7) << 3), 0x24, off]);
                    pro.extend(s);
                    let mut l = vec![0xf3];
                    l.extend(rexr(x));
                    l.extend([0x0f, 0x6f, 0x44 | ((x & 7) << 3), 0x24, off]);
                    epi.extend(l);
                }
                epi.extend([0x48, 0x81, 0xc4, 0xa8, 0, 0, 0]); // add rsp, 0xa8
                // Final layout: pro | w (without its final ret) | epi | ret
                let ret_pos = w.len() - 1;
                w.truncate(ret_pos);
                let mut code = pro.clone();
                let base_off = code.len();
                code.extend(&w);
                code.extend(&epi);
                code.push(0xc3);
                let entry = page as usize;
                let site_va = entry + base_off + site;
                let ret_va = entry + base_off + ret_at;
                let stub_va = entry + 0x800;
                let stub = build_insertq_stub(stub_va, ret_va, dst, src, len, idx).unwrap();
                let rel = (stub_va as i64 - (site_va as i64 + 5)) as i32;
                code[base_off + site + 1..base_off + site + 5].copy_from_slice(&rel.to_le_bytes());
                std::ptr::copy_nonoverlapping(code.as_ptr(), page, code.len());
                std::ptr::copy_nonoverlapping(stub.as_ptr(), stub_va as *mut u8, stub.len());
                let f: extern "system" fn(*mut u64) = std::mem::transmute(entry);
                for (d, s) in [(0x1122_3344_5566_7788u64, 0xa1b2_c3d4_e5f6_0718u64), (u64::MAX, 0), (0, u64::MAX)] {
                    let mut buf = [d, 0xdead_beef_dead_beef, s, 0x0bad_f00d_0bad_f00d];
                    f(buf.as_mut_ptr());
                    let want = if dst == src { reference(d, d, len, idx) } else { reference(d, s, len, idx) };
                    assert_eq!(buf[0], want, "insertq xmm{dst}, xmm{src}, {len}, {idx}");
                    assert_eq!(buf[1], 0, "high quadword zeroed as console_insn does");
                }
            }
            VirtualFree(page.cast(), 0, MEM_RELEASE);
        }
    }

    #[cfg(windows)]
    #[test]
    fn clzero_standard_and_preinc_stubs_zero_exact_lines_and_preserve_regs() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
        };
        // SAFETY: allocates fresh RWX test pages we own and free before returning.
        unsafe {
            let page = VirtualAlloc(
                std::ptr::null(),
                4096,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            ) as *mut u8;
            assert!(!page.is_null());

            // Test 1: Standard loop (`clzero; add rax, 0x40; cmp rax, rdx; jb -12`)
            // Wrapper: `mov rax, rcx ; <5-byte jmp + 7 nops> ; ret` (rcx=start, rdx=end)
            let entry_a = page as usize;
            let site_a = entry_a + 3;
            let ret_a = site_a + 12;
            let stub_a = entry_a + 0x100;
            let code_a = build_clzero_stub(stub_a, ret_a, ClzeroKind::Standard { cmp: [0x48, 0x39, 0xd0] }).unwrap();
            std::ptr::copy_nonoverlapping(code_a.as_ptr(), stub_a as *mut u8, code_a.len());
            let mut wrap_a = vec![0x48, 0x89, 0xc8]; // mov rax, rcx
            wrap_a.push(0xe9);
            wrap_a.extend(((stub_a as i64 - (site_a as i64 + 5)) as i32).to_le_bytes());
            wrap_a.resize(3 + 12, 0x90);
            wrap_a.push(0xc3); // ret
            std::ptr::copy_nonoverlapping(wrap_a.as_ptr(), entry_a as *mut u8, wrap_a.len());

            // 5 cache lines of 0xAA, pass an UNALIGNED pointer (+13 bytes inside line 1) to verify `& !63`.
            let mut buf = vec![0xAAu8; 64 * 5];
            let aligned_base = (buf.as_mut_ptr() as usize).next_multiple_of(64);
            let off = aligned_base - buf.as_mut_ptr() as usize;
            let start = aligned_base + 64 + 13; // unaligned inside line 1
            let end = aligned_base + 64 * 3 + 13; // 2 lines: line 1 and line 2
            let fn_a: extern "system" fn(usize, usize) -> usize = std::mem::transmute(entry_a);
            let out_rax = fn_a(start, end);
            assert_eq!(out_rax, end);
            assert!(buf[off..off + 64].iter().all(|&b| b == 0xAA), "guard line before untouched");
            assert!(buf[off + 64..off + 192].iter().all(|&b| b == 0), "2 target lines zeroed");
            assert!(buf[off + 192..off + 256].iter().all(|&b| b == 0xAA), "guard line after untouched");

            // Test 2: PreInc loop (`mov rax, rdx; add rdx, 0x40; clzero; cmp rdx, r8; jb -15`)
            // Wrapper: `mov rdx, rcx ; mov r8, rdx_arg ; ... ; mov rax, rdx ; ret`
            // Calling convention: rcx = start, rdx = end -> copy rdx->r8, rcx->rdx.
            let entry_b = entry_a + 0x200;
            let site_b = entry_b + 6;
            let ret_b = site_b + 15;
            let stub_b = entry_a + 0x300;
            let code_b = build_clzero_stub(
                stub_b,
                ret_b,
                ClzeroKind::PreInc {
                    mov_rax: [0x48, 0x89, 0xd0],
                    add_cur: [0x48, 0x83, 0xc2, 0x40],
                    cmp: [0x4c, 0x39, 0xc2],
                },
            )
            .unwrap();
            std::ptr::copy_nonoverlapping(code_b.as_ptr(), stub_b as *mut u8, code_b.len());
            let mut wrap_b = vec![0x49, 0x89, 0xd0, 0x48, 0x89, 0xca]; // mov r8, rdx ; mov rdx, rcx
            wrap_b.push(0xe9);
            wrap_b.extend(((stub_b as i64 - (site_b as i64 + 5)) as i32).to_le_bytes());
            wrap_b.resize(6 + 15, 0x90);
            wrap_b.extend([0x48, 0x89, 0xd0, 0xc3]); // mov rax, rdx ; ret
            std::ptr::copy_nonoverlapping(wrap_b.as_ptr(), entry_b as *mut u8, wrap_b.len());

            buf.fill(0x55);
            let fn_b: extern "system" fn(usize, usize) -> usize = std::mem::transmute(entry_b);
            let out_rdx = fn_b(aligned_base + 64, aligned_base + 192);
            assert_eq!(out_rdx, aligned_base + 192);
            assert!(buf[off..off + 64].iter().all(|&b| b == 0x55));
            assert!(buf[off + 64..off + 192].iter().all(|&b| b == 0));
            assert!(buf[off + 192..off + 256].iter().all(|&b| b == 0x55));

            VirtualFree(page.cast(), 0, MEM_RELEASE);
        }
    }

    #[cfg(windows)]
    #[test]
    fn wait_sites_patch_in_place_and_reject_mismatches() {
        use windows_sys::Win32::System::Memory::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
        };
        let total = 0x500_0000usize;
        // SAFETY: synthetic image allocation freed before return.
        unsafe {
            let mem = VirtualAlloc(
                std::ptr::null(),
                total,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            ) as *mut u8;
            assert!(!mem.is_null());
            for s in WAIT_SITES {
                std::ptr::copy_nonoverlapping(s.expected.as_ptr(), mem.add(s.window_rva), s.expected.len());
            }
            let r = apply_forced(mem as usize, total, false, true, false, false);
            assert_eq!(r.wait_patched, 4);
            assert_eq!(r.mismatched, 0);
            let slice = std::slice::from_raw_parts(mem, total);
            for s in WAIT_SITES {
                let at = s.window_rva + s.patch_offset;
                assert_eq!(&slice[at..at + 3], &s.replacement);
            }
            // Second pass must detect mismatch (already patched) and touch nothing.
            let r2 = apply_forced(mem as usize, total, false, true, false, false);
            assert_eq!(r2.wait_patched, 0);
            assert_eq!(r2.mismatched, 4);
            VirtualFree(mem.cast(), 0, MEM_RELEASE);
        }
    }
}
