//! The client half of the host's wire, shared by every app that draws plugin pages: one
//! session per plugin, the calls over it and the feed of what changed.

#![forbid(unsafe_code)]

pub mod feed;
#[cfg(test)]
#[path = "../../test_support/host_binary/mod.rs"]
mod host_binary;
pub mod host_version;
pub mod picker;
pub mod restart;
pub mod session;
pub mod sidecar;
mod work;

/// Runs one future to its end on a runtime of its own, so not from inside one. Input: the
/// future. Output: its value.
pub(crate) fn block_on<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime builds")
        .block_on(work)
}
