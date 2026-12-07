//! Thread roles for the counters of `LARP_COPY_SLABS`, `LARP_HEAP_AHEAD` and
//! `LARP_BUFFER_AHEAD` (cnf-extras public package, 7 Dec, GPL-3.0-or-later;
//! its `LARP_HOST_STALL=report` timing is not ported, only the roles).

use std::cell::Cell;

pub(crate) const C_SLAB_WORKER: u8 = 4;
pub(crate) const C_AHEAD_WORKER: u8 = 7;

thread_local! {
    /// A role this thread said it has ([`set_role`]); `u8::MAX` none.
    static ROLE: Cell<u8> = const { Cell::new(u8::MAX) };
}

/// Whether the calling thread is `crate::bufahead`'s worker.
pub(crate) fn ahead_worker() -> bool {
    ROLE.get() == C_AHEAD_WORKER
}

/// Whether the calling thread is one of the title's (they carry no Rust
/// name; the layer's threads are all named), with no role of ours.
// shortcut: the package told recording/render/submit threads apart by its
// submit-split hooks (not ported); counts here are "any title thread".
pub(crate) fn frame_thread() -> bool {
    ROLE.get() == u8::MAX && std::thread::current().name().is_none()
}

/// The calling thread is the slab worker or the buffer-ahead worker (`C_*`).
pub(crate) fn set_role(class: u8) {
    ROLE.set(class);
}
