//! The client half of the host's wire, shared by every app that draws plugin pages: one
//! session per plugin, the calls over it and the feed of what changed.

#![forbid(unsafe_code)]

pub mod feed;
pub mod picker;
pub mod session;

/// Runs one future to its end on a runtime of its own. Input: the future. Output: its value.
#[cfg(all(test, unix))]
pub(crate) fn block_on<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a test runtime builds")
        .block_on(work)
}
