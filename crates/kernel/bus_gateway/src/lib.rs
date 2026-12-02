#![forbid(unsafe_code)]

mod gateway;
mod grants;

#[cfg(any(test, feature = "test-support"))]
pub use gateway::AllOn;
pub use gateway::{Caller, EMIT_BATCH_MAX, Emits, Gateway, HOPS_MAX, Refusals, Switches};
pub use grants::{Grants, PERMISSIONS_MAX, PLUGINS_MAX, SERVED_STEMS_MAX};

#[cfg(test)]
mod core_tests;
#[cfg(test)]
mod emit_tests;
#[cfg(test)]
mod endpoint_tests;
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
