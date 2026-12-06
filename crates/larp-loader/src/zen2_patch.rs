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

/// What happened when patching a Zen 2 instruction group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub host_has_clzero: bool,
    pub host_has_mwaitx: bool,
    pub clzero_patched: usize,
    pub wait_patched: usize,
    pub mismatched: usize,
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
    unsafe { apply_forced(base, size, !host_has_clzero, !host_has_mwaitx, host_has_clzero, host_has_mwaitx) }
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

#[cfg(test)]
mod tests {
    use super::*;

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
