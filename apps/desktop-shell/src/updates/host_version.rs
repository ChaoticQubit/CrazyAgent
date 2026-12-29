//! The shell's side of the shared rule for a host of another build.

use host_client::session::DESKTOP_SLOT;

use crate::link::{Link, Sidecar};

#[cfg(all(test, unix))]
#[path = "host_version_tests.rs"]
mod tests;

/// The link the app starts with, once the host behind it is one this app may use, by
/// [`host_client::host_version::settle`] as the desktop.
/// Inputs: the started sidecar and its link, the owner's answer for a count of running
/// work, and how to start this app's own host. Output: the sidecar and link to use.
pub fn settle(
    started: (Option<Sidecar>, Link),
    agree: impl Fn(u64) -> bool,
    start: impl Fn() -> (Option<Sidecar>, Link),
) -> (Option<Sidecar>, Link) {
    host_client::host_version::settle(started, DESKTOP_SLOT, agree, start)
}
