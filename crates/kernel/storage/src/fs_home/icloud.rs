/// The flag macOS sets on an entry whose data lives only in iCloud, so reading it would
/// fetch it.
#[cfg(target_os = "macos")]
pub(super) const SF_DATALESS: u32 = 0x4000_0000;

/// Placeholders for rows on any Unix: a thread that asks reads an entry whose mode is
/// exactly [`fake::MODE`] as only in iCloud, and a row lands it by changing its mode.
#[cfg(all(test, unix))]
pub(crate) mod fake {
    use std::cell::Cell;

    pub(crate) const MODE: u32 = 0o701;

    thread_local! {
        static ON: Cell<bool> = const { Cell::new(false) };
    }

    /// Makes this thread read entries of mode [`MODE`] as placeholders. Output: none.
    pub(crate) fn placeholders() {
        ON.with(|on| on.set(true));
    }

    /// Whether this thread asked for fake placeholders. Output: the answer.
    pub(crate) fn on() -> bool {
        ON.with(Cell::get)
    }
}
