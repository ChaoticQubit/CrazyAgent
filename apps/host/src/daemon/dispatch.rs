use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use bus_gateway::listener::REPLY_BYTES_MAX;
use bus_gateway::{Gateway, Grants};
use kernel_storage::fs_home::ticket::Tickets;
use sdk::generated::envelope::call_wire;
use sdk::wire::{CALL_BYTES_MAX, refusal_to_wire};
use sdk::{Access, CAPABILITIES};
use sdk_host::{Bound, Providers};
use serde::Deserialize;

use crate::gateway::host_refusals;
use crate::generated_served::served::served;
use crate::sdk_fs::FsCaps;
use crate::sdk_questions::{QuestionsCaps, Runs};
use crate::sdk_service::{OsManager, ServiceCaps, host_service};
use crate::sdk_settings::SettingsCaps;
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::sdk_update::UpdateCaps;
use crate::session::STORE_FAILED;
use crate::store;
use crate::switches::HostSwitches;
use crate::workflow_graphs::Graphs;

use super::requests::refused;

#[cfg(test)]
mod tests;

/// The refusal of a write capability called in the render phase, before the gateway.
pub const CALL_IN_RENDER: &str = "plugin_call_in_render";

/// The refusal of a write capability called in the act phase while no write path is served.
pub const WRITE_UNSERVED: &str = "call_write_unserved";

/// The bytes a reply adds around a call's output: `{"output":` and `}`.
const OUTPUT_FRAME_BYTES: usize = 11;

const _: () = assert!(CALL_BYTES_MAX + OUTPUT_FRAME_BYTES <= REPLY_BYTES_MAX);

/// The move tickets the host holds, shared by every call of the process.
static TICKETS: Tickets = Tickets::new();

/// The phase a client makes a call in, set by the export of the plugin module that called:
/// `render` may only read, `act` may write.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Render,
    Act,
}

/// The host's calls of a session's plugin through the gateway: the state root every call
/// opens its own read connection on, the grant table the gateway checks and the owner's
/// plugin switches as they stood when the host started.
pub struct Dispatch {
    state_root: PathBuf,
    grants: &'static Grants,
    switches: HostSwitches,
}

impl Dispatch {
    /// The dispatcher over a state root, a grant table and the switches. Inputs: the state
    /// root, the grants and the switches loaded at start. Output: the dispatcher.
    pub fn new(state_root: PathBuf, grants: &'static Grants, switches: HostSwitches) -> Self {
        Self {
            state_root,
            grants,
            switches,
        }
    }

    /// Runs one capability call as a plugin and answers the wire's JSON. A write capability
    /// is refused before the gateway: `plugin_call_in_render` in the render phase and
    /// `call_write_unserved` in the act phase. Every other call runs on a read connection of
    /// its own in one deferred transaction that is never committed, through the gateway
    /// bound to the plugin, with the storage, fs and questions providers, the switches loaded at start and the
    /// served code of the four served namespaces.
    ///
    /// Inputs: the session's plugin, the phase, the capability name and its input envelope.
    /// Output: `{"output":..}`, `{"refusal":..}` when the gateway or a provider refused the
    /// call, or `{"refused":".."}` with a fixed code.
    pub fn call(
        &self,
        plugin: &'static str,
        phase: Phase,
        capability: &str,
        input: &[u8],
    ) -> Vec<u8> {
        let writes = CAPABILITIES
            .iter()
            .any(|known| known.name == capability && known.access == Access::Write);
        if writes {
            return match phase {
                Phase::Render => refused(CALL_IN_RENDER),
                Phase::Act => refused(WRITE_UNSERVED),
            };
        }
        let Ok(mut db) = store::reader(&self.state_root) else {
            return refused(STORE_FAILED);
        };
        let Ok(tx) = db.transaction() else {
            return refused(STORE_FAILED);
        };
        let log = HostLog::reading(&tx);
        let storage = StorageCaps::new(&log, now_ms());
        let fs = FsCaps::new(&tx, None, &TICKETS);
        let settings = SettingsCaps::new(&log, now_ms());
        let describe = || {
            std::env::current_exe()
                .ok()
                .and_then(|program| host_service(program, &self.state_root).ok())
        };
        let service = ServiceCaps::new(&describe, &OsManager);
        let update = UpdateCaps::new(&self.state_root);
        let runs = Runs {
            grants: self.grants,
            switches: &self.switches,
            graphs: &Graphs,
        };
        let questions = QuestionsCaps::new(&log, now_ms(), runs);
        let providers = Providers {
            questions: &questions,
            storage: &storage,
            fs: &fs,
            workflow_graphs: &Graphs,
            settings: &settings,
            sandbox: &settings,
            service: &service,
            update: &update,
            ..Providers::NONE
        };
        let served = served();
        let gateway = Gateway::new(self.grants, host_refusals(), &self.switches);
        let host = Bound::serving(gateway.bind(plugin), &providers, &served);
        let result = call_wire(&host, capability, input);
        let healthy = log.healthy().is_ok();
        drop(tx);
        match (result, healthy) {
            (Ok(output), true) => output_reply(&output),
            (Ok(_), false) => refused(STORE_FAILED),
            (Err(refusal), _) => {
                format!(r#"{{"refusal":{}}}"#, refusal_to_wire(&refusal)).into_bytes()
            }
        }
    }
}

/// The reply of a successful call, the output embedded as the raw JSON `call_wire` wrote.
/// Input: the output. Output: the JSON.
fn output_reply(output: &[u8]) -> Vec<u8> {
    let mut reply = Vec::with_capacity(output.len() + OUTPUT_FRAME_BYTES);
    reply.extend_from_slice(br#"{"output":"#);
    reply.extend_from_slice(output);
    reply.push(b'}');
    reply
}

/// The wall clock in milliseconds since the epoch. Output: the time, 0 before the epoch.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}
