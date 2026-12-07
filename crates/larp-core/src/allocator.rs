//! Rust global allocator selector (`mimalloc` by default, or the OS heap with
//! `LARP_HEAP=system`).
//!
//! Profiling across recording/submit/DirectStorage workers showed ~14–15% of
//! CPU samples spent contending on Windows's process heap lock. `mimalloc`
//! gives every thread lock-free local free lists while keeping the title's own
//! Win32 `HeapAlloc` allocations completely untouched.

use std::alloc::{GlobalAlloc, Layout};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

const MI_OPTION_EAGER_COMMIT: i32 = 3;
const MI_OPTION_ABANDONED_PAGE_PURGE: i32 = 12;
const MI_OPTION_PURGE_DELAY: i32 = 15;
const MI_OPTION_ARENA_PURGE_MULT: i32 = 24;

#[cfg(windows)]
fn configure_mimalloc() {
    unsafe extern "C" {
        fn mi_option_set(option: i32, value: std::ffi::c_long);
    }
    // Return retired/abandoned segments promptly on Windows and commit pages on
    // demand rather than eagerly committing 32 MiB segments per worker thread.
    // SAFETY: `mi_option_set` mutates only static option descriptors without allocating.
    unsafe {
        mi_option_set(MI_OPTION_EAGER_COMMIT, 0);
        mi_option_set(MI_OPTION_ABANDONED_PAGE_PURGE, 1);
        mi_option_set(MI_OPTION_PURGE_DELAY, 0);
        mi_option_set(MI_OPTION_ARENA_PURGE_MULT, 1);
    }
}

/// Decided at the first allocation without allocating (reads `LARP_HEAP` into
/// a stack buffer) and never changes for the lifetime of the process.
#[cfg(windows)]
pub fn use_mimalloc() -> bool {
    static WHICH: AtomicU8 = AtomicU8::new(0);
    loop {
        match WHICH.load(Relaxed) {
            1 => return false,
            2 => return true,
            3 => std::hint::spin_loop(),
            _ => {
                if WHICH.compare_exchange(0, 3, std::sync::atomic::Ordering::Acquire, Relaxed).is_err() {
                    continue;
                }
                #[link(name = "kernel32")]
                unsafe extern "system" {
                    fn GetEnvironmentVariableW(name: *const u16, buffer: *mut u16, size: u32) -> u32;
                }
                const NAME: [u16; 10] = {
                    let text = b"LARP_HEAP\0";
                    let mut wide = [0u16; 10];
                    let mut i = 0;
                    while i < text.len() {
                        wide[i] = text[i] as u16;
                        i += 1;
                    }
                    wide
                };
                let mut value = [0u16; 16];
                // SAFETY: NUL-terminated UTF-16 name and valid stack buffer.
                let n = unsafe { GetEnvironmentVariableW(NAME.as_ptr(), value.as_mut_ptr(), value.len() as u32) } as usize;
                let system = n == 6
                    && value[..6]
                        .iter()
                        .zip(b"system")
                        .all(|(&w, &b)| w == u16::from(b) || w == u16::from(b.to_ascii_uppercase()));
                if !system {
                    configure_mimalloc();
                }
                WHICH.store(if system { 1 } else { 2 }, std::sync::atomic::Ordering::Release);
                return !system;
            }
        }
    }
}

#[cfg(not(windows))]
pub fn use_mimalloc() -> bool {
    true
}

/// Allocator dispatching to `mimalloc::MiMalloc` or `std::alloc::System`.
pub struct LarpAlloc;

// SAFETY: Every call forwards unchanged to the single allocator selected once
// for the entire lifetime of the process by `use_mimalloc()`.
unsafe impl GlobalAlloc for LarpAlloc {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe {
            if use_mimalloc() {
                mimalloc::MiMalloc.alloc(layout)
            } else {
                std::alloc::System.alloc(layout)
            }
        }
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        unsafe {
            if use_mimalloc() {
                mimalloc::MiMalloc.alloc_zeroed(layout)
            } else {
                std::alloc::System.alloc_zeroed(layout)
            }
        }
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe {
            if use_mimalloc() {
                mimalloc::MiMalloc.dealloc(ptr, layout);
            } else {
                std::alloc::System.dealloc(ptr, layout);
            }
        }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        unsafe {
            if use_mimalloc() {
                mimalloc::MiMalloc.realloc(ptr, layout, new_size)
            } else {
                std::alloc::System.realloc(ptr, layout, new_size)
            }
        }
    }
}

/// Non-blocking return of retired/abandoned `mimalloc` segments back to OS
/// commit (`mi_collect(false)`). Safe to call periodically on a report thread.
pub fn collect() {
    if !use_mimalloc() {
        return;
    }
    unsafe extern "C" {
        fn mi_collect(force: bool);
    }
    // SAFETY: `mimalloc` links `libmimalloc-sys`; `mi_collect(false)` does not
    // take exclusive global locks.
    unsafe { mi_collect(false) };
}

/// Aggressive `mimalloc` segment & abandoned-arena purge (`mi_collect(true)`)
/// used once startup compilation finishes or when Windows commit/RAM drops low.
pub fn collect_force() {
    if !use_mimalloc() {
        return;
    }
    unsafe extern "C" {
        fn mi_collect(force: bool);
    }
    // SAFETY: `mimalloc` links `libmimalloc-sys`.
    unsafe { mi_collect(true) };
}

/// Current OS commit held by `mimalloc` arenas in bytes, or `None` when using
/// the system heap.
pub fn commit_bytes() -> Option<u64> {
    if !use_mimalloc() {
        return None;
    }
    unsafe extern "C" {
        fn mi_process_info(
            elapsed_msecs: *mut usize,
            user_msecs: *mut usize,
            system_msecs: *mut usize,
            current_rss: *mut usize,
            peak_rss: *mut usize,
            current_commit: *mut usize,
            peak_commit: *mut usize,
            page_faults: *mut usize,
        );
    }
    let mut current_commit: usize = 0;
    // SAFETY: `mi_process_info` treats null pointers as unused outputs and writes `current_commit`.
    unsafe {
        mi_process_info(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut current_commit,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
    }
    Some(current_commit as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_bytes_and_collect_do_not_panic() {
        let _active = use_mimalloc();
        collect();
        let _commit = commit_bytes();
    }
}
