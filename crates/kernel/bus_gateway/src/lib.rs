#![forbid(unsafe_code)]

/// The owner's confirm tokens: single use, short lived, bound to a session, a capability and
/// an input.
mod confirm;
/// The owner-class endpoints, named by path: the listeners, their clients, the check of the
/// peer at each end and the bounded frame reader; a Unix socket guarded by its parent folder,
/// or on Windows a named pipe whose pipes file in that folder pins the serving process.
pub mod endpoint;
mod gateway;
mod grants;
/// The host's accept loop over the endpoint: its client limits, the bound listener over an
/// owner-only folder, the bounded serve with the peer check before any read, and the client
/// connector that checks the host's user.
pub mod listener;
/// What every owner client shares with the host: the owner packet layout and its wiped
/// token buffers.
pub mod owner_client;

pub use confirm::{
    CONFIRM_LIMIT, CONFIRM_NOT_GUARDED, CONFIRM_REFUSED, CONFIRM_TOKENS_MAX, CONFIRM_TTL_MS,
    Confirmed, Confirms,
};
#[cfg(any(test, feature = "test-support"))]
pub use gateway::AllOn;
pub use gateway::{Caller, EMIT_BATCH_MAX, Emits, Gateway, HOPS_MAX, Refusals, Switches};
pub use grants::{Grants, PERMISSIONS_MAX, PLUGINS_MAX, SERVED_STEMS_MAX};

#[cfg(test)]
mod confirm_tests;
#[cfg(test)]
mod core_tests;
#[cfg(test)]
mod emit_tests;
#[cfg(test)]
mod endpoint_tests;
#[cfg(test)]
mod listener_tests;
#[cfg(test)]
#[path = "../../common/src/perf_kit.rs"]
mod perf_kit;
#[cfg(test)]
mod perf_tests;
#[cfg(test)]
mod serve_tests;
#[cfg(test)]
mod table_tests;
#[cfg(test)]
mod tests;
