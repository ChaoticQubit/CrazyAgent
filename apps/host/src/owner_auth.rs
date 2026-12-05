/// The two owner capability files of an owner generation, one per owner client kind: the
/// terminal's and the desktop app's. The kernel engine secret list names each, so no agent
/// profile built on it reads them.
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) const KEYS: [&str; 2] = ["owner-tui.cap", "owner-desktop.cap"];

#[cfg(test)]
mod tests;
