#![forbid(unsafe_code)]

extern crate alloc;

#[allow(clippy::too_many_arguments, clippy::large_const_arrays)]
pub mod generated;

pub mod address;

/// The SDK modules capgen writes from `capgen/fixture_served`: a kernel stem and two
/// plugin-served stems, for the host crate's served rows; never part of a release build.
#[cfg(feature = "test-support")]
pub mod fixture_served;
/// JSON for plugins: bounded reading, typed access, and a writer for request bodies.
pub mod hidden;
pub mod json;
pub mod launch;
mod marks;
/// Which characters a reader cannot see, or reads in another order.
pub mod text;
pub mod wire;
pub use generated::CAPABILITIES;
pub use generated::host::Host;
pub use generated::net;
pub use generated::process;
pub use generated::secrets;
pub use generated::settings;
pub use hidden::{hidden_char, hidden_text};
pub use marks::MARKS_MAX;

/// Why the bus did not complete a call: no grant, a tier above the caller's, the caller
/// turned off by the owner, the provider's rejection, or its failure. Rejected and Failed
/// carry the provider's code unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NotGranted {
        capability: &'static str,
        needs: &'static str,
    },
    TierTooHigh {
        capability: &'static str,
    },
    PluginOff {
        capability: &'static str,
    },
    Rejected {
        code: String,
    },
    Failed {
        code: String,
    },
}

/// The plugin tiers, lowest first; a caller may use its own tier or lower.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Kernel,
    T1,
    T2,
    T3,
}

/// What a call of a capability does to state, as its `.cap` file declares: `Read` changes
/// nothing, `Write` may change stored data, the event log, a process, the network or a held
/// secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// One capability's static facts, as capgen writes them: name, tier, permission, whether a
/// call reads or writes, and the event kinds a call of it may emit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability {
    pub name: &'static str,
    pub tier: Tier,
    pub needs: &'static str,
    pub access: Access,
    pub emits: &'static [&'static str],
}

/// The most bytes one `text` value of a capability call may hold.
pub const TEXT_BYTES_MAX: usize = 8_192;
/// The most bytes one `bytes` value of a capability call may hold.
pub const BYTES_MAX: usize = 4_194_304;
/// The most items one `list` value of a capability call may hold.
pub const LIST_ITEMS_MAX: usize = 64;
/// The most bytes one event body a serving plugin emits may hold.
pub const EMIT_BODY_BYTES_MAX: usize = TEXT_BYTES_MAX;

/// Encodes a generated event body as the closed JSON the gateway hands on. Input: the
/// body, a type capgen writes with no map, so encoding cannot fail. Output: the bytes.
pub fn event_body<T: serde::Serialize>(body: &T) -> alloc::vec::Vec<u8> {
    serde_json::to_vec(body).expect("a generated event body encodes")
}

/// Decodes a delivered event body as its generated type, the inverse of [`event_body`]:
/// a body over [`wire::EVENT_BODY_BYTES_MAX`], not JSON, or not the kind's closed shape is
/// refused, never decoded with fields dropped. Input: the body bytes. Output: the body, or
/// `subscriber_body_undecodable`.
pub fn event_decode<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Refusal> {
    if body.len() > wire::EVENT_BODY_BYTES_MAX {
        return Err(Refusal::Failed {
            code: "subscriber_body_undecodable".into(),
        });
    }
    serde_json::from_slice(body).map_err(|_| Refusal::Failed {
        code: "subscriber_body_undecodable".into(),
    })
}

#[cfg(test)]
mod events_tests;
#[cfg(test)]
pub mod fixture_generated;
#[cfg(test)]
pub mod fixture_two;
#[cfg(test)]
pub mod fixture_wire;
#[cfg(test)]
mod json_tests;
#[cfg(test)]
mod tests;
