//! Something of ours done right after one call in the title's code returns,
//! whatever the function called takes and returns.
//!
//! The call (`E8 rel32`) is aimed at a stub that names the site and jumps
//! to a thunk. The thunk keeps the return address aside, puts its own
//! second half in its place and jumps to the function the title called,
//! which so runs with the argument registers (rcx, rdx, r8, r9, r10, xmm0
//! to xmm3) and the stack exactly as the title set them. When it returns, the thunk calls what was asked for, with the
//! first argument (rcx) the function was called with, and returns to the
//! title with the function's rax and xmm0. While the function runs, a walk
//! of the thread's stack is wrong above it: the address it returns to is
//! no function's.

use std::cell::RefCell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc, VirtualProtect,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::detour::{DetourError, call_site};

/// A site: the function its call named, and what runs after it (with the
/// call's rcx and the site's cookie). Written once, before its call is
/// changed (no title code runs then), and only read after: three words
/// read without a lock, so nothing on the call's path can be poisoned or
/// waited on.
struct Site {
    callee: AtomicUsize,
    after: AtomicUsize,
    cookie: AtomicUsize,
}

/// Sites at most.
const MOST: usize = 256;
static SITES: [Site; MOST] =
    [const { Site { callee: AtomicUsize::new(0), after: AtomicUsize::new(0), cookie: AtomicUsize::new(0) } }; MOST];
/// Sites taken; only `call_after` (under [`TAKING`]) adds one.
static TAKEN: AtomicUsize = AtomicUsize::new(0);
static TAKING: Mutex<()> = Mutex::new(());

/// Panics of a routine run after a call, caught (`LARP_HOOK_CATCH`: must be 0).
static ROUTINE_PANICS: AtomicU64 = AtomicU64::new(0);
/// Returns with no call entered on the thread (must be 0; the process ends).
static UNPAIRED: AtomicU64 = AtomicU64::new(0);

/// Panics caught in routines run after a call (must be 0).
#[allow(dead_code)]
pub fn after_routine_panics() -> u64 {
    ROUTINE_PANICS.load(Ordering::Relaxed)
}

/// Returns met with no call entered on their thread (must be 0).
#[allow(dead_code)]
pub fn after_unpaired() -> u64 {
    UNPAIRED.load(Ordering::Relaxed)
}

thread_local! {
    /// The calls under way on this thread: site, return address, rcx.
    static UNDER_WAY: RefCell<Vec<(usize, usize, usize)>> = const { RefCell::new(Vec::new()) };
}

extern "C" fn enter(site: usize, back: usize, first: usize) -> usize {
    UNDER_WAY.with_borrow_mut(|calls| calls.push((site, back, first)));
    SITES[site].callee.load(Ordering::Acquire)
}

extern "C" fn leave() -> usize {
    let Some((site, back, first)) = UNDER_WAY.try_with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.pop())).ok().flatten()
    else {
        // No return address to go back to: nothing can go on. Said, then
        // ended (a panic here ended the process too, unnamed).
        UNPAIRED.fetch_add(1, Ordering::Relaxed);
        let text = "larp: after-call stub reached with no call entered on this thread (larp-loader after.rs); ending the process";
        eprintln!("{text}");
        tracing::error!("{text}");
        std::process::abort();
    };
    let s = &SITES[site];
    // SAFETY: stored by `call_after` from a `fn(usize, usize)` before the
    // call was changed.
    let after = unsafe { std::mem::transmute::<usize, fn(usize, usize)>(s.after.load(Ordering::Acquire)) };
    let cookie = s.cookie.load(Ordering::Relaxed);
    // Our routine only: the title's function has returned already. A panic
    // in it is caught and named; the title goes on as if no routine ran.
    if let Err(p) = std::panic::catch_unwind(move || after(first, cookie)) {
        routine_panicked(site, p);
    }
    back
}

#[cold]
#[inline(never)]
fn routine_panicked(site: usize, p: Box<dyn std::any::Any + Send>) {
    let n = ROUTINE_PANICS.fetch_add(1, Ordering::Relaxed) + 1;
    let what = p
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "(not a text)".into());
    if n <= 16 {
        let text = format!(
            "hook guard: after-call routine of site {site} panicked ({what}); skipped, the title goes on (after-call routines' panics {n}, must be 0)"
        );
        eprintln!("{text}");
        tracing::error!("{text}");
    }
}

unsafe extern "C" {
    fn larp_after_thunk();
}

std::arch::global_asm!(
    "
    .globl larp_after_thunk
    .def larp_after_thunk; .scl 2; .type 32; .endef
larp_after_thunk:
    push rcx
    push rdx
    push r8
    push r9
    sub rsp, 0x68
    movups [rsp + 0x20], xmm0
    movups [rsp + 0x30], xmm1
    movups [rsp + 0x40], xmm2
    movups [rsp + 0x50], xmm3
    mov [rsp + 0x60], r10
    mov r8, rcx
    mov rdx, [rsp + 0x88]
    mov rcx, r11
    call {enter}
    movups xmm0, [rsp + 0x20]
    movups xmm1, [rsp + 0x30]
    movups xmm2, [rsp + 0x40]
    movups xmm3, [rsp + 0x50]
    mov r10, [rsp + 0x60]
    add rsp, 0x68
    pop r9
    pop r8
    pop rdx
    pop rcx
    lea r11, [rip + 2f]
    mov [rsp], r11
    jmp rax
2:
    sub rsp, 0x40
    mov [rsp + 0x20], rax
    movups [rsp + 0x28], xmm0
    call {leave}
    mov r11, rax
    mov rax, [rsp + 0x20]
    movups xmm0, [rsp + 0x28]
    add rsp, 0x40
    jmp r11
    ",
    enter = sym enter,
    leave = sym leave,
);

/// Makes the call at `target` (the bytes `old`, `E8 rel32`) run `after`
/// when the function it names has returned, with the rcx that function
/// was called with and `cookie`.
///
/// # Safety
/// `target` is a call instruction of mapped title code with the bytes
/// `old`; the function it names returns to its caller (no jump out past
/// it, no exception through it); no title code runs yet.
pub unsafe fn call_after(target: usize, old: &[u8; 5], after: fn(usize, usize), cookie: usize) -> Result<(), DetourError> {
    const STUB: usize = 24;
    let callee = (target + 5).wrapping_add_signed(i32::from_le_bytes([old[1], old[2], old[3], old[4]]) as isize);
    let site = {
        let _taking = TAKING.lock().unwrap_or_else(|e| e.into_inner());
        let site = TAKEN.load(Ordering::Relaxed);
        if site >= MOST {
            return Err(DetourError::NoRoom(target));
        }
        let s = &SITES[site];
        s.callee.store(callee, Ordering::Release);
        s.after.store(after as usize, Ordering::Release);
        s.cookie.store(cookie, Ordering::Release);
        // Published before the call is changed (below), with release order.
        TAKEN.store(site + 1, Ordering::Release);
        site
    };
    // `mov r11, site; mov rax, thunk; jmp rax`, in a page of its own.
    let mut code = [0xCCu8; STUB];
    code[..2].copy_from_slice(&[0x49, 0xBB]);
    code[2..10].copy_from_slice(&(site as u64).to_le_bytes());
    code[10..12].copy_from_slice(&[0x48, 0xB8]);
    code[12..20].copy_from_slice(&(larp_after_thunk as *const () as u64).to_le_bytes());
    code[20..22].copy_from_slice(&[0xFF, 0xE0]);
    // SAFETY: a fresh allocation of ours, written and then made executable;
    // the call is replaced as `call_site` requires, by contract.
    unsafe {
        let stub = VirtualAlloc(std::ptr::null(), STUB, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as usize;
        if stub == 0 {
            return Err(DetourError::NoRoom(target));
        }
        std::ptr::copy_nonoverlapping(code.as_ptr(), stub as *mut u8, STUB);
        let mut was = 0u32;
        VirtualProtect(stub as *const _, STUB, PAGE_EXECUTE_READ, &mut was);
        FlushInstructionCache(GetCurrentProcess(), stub as *const _, STUB);
        call_site(target, old, stub)
    }
}
