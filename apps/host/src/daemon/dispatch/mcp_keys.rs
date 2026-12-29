use std::sync::{Arc, PoisonError};

use bus_gateway::{Confirmed, Emits, Gateway, Grants};
use kernel_security::secrets::OwnerEntry;
use rusqlite::{Connection, TransactionBehavior};
use sdk::Refusal;
use sdk::secrets;
use sdk_host::{Bound, Providers};

use super::model_keys::forgotten;
use super::paste::Turn;
use super::{Dispatch, now_ms, reply, secrets_of};
use crate::agents::KEY_CHARS_MIN;
use crate::gateway::host_refusals;
use crate::sdk_emit::HostEmits;
use crate::sdk_storage::StorageCaps;
use crate::serving::{self, Serving};
use crate::session::STORE_FAILED;
use crate::switches::HostSwitches;

/// The call that stores a command server's key as the owner types it.
pub(super) const SAVE: &str = "mcp.save_secret";

/// The calls after which a server's stored keys may no longer be wanted.
pub(super) const DROPS_KEYS: [&str; 3] = ["mcp.change", "mcp.forget_secret", "mcp.remove"];

/// The plugin whose keys these are.
pub(super) const PLUGIN: &str = "mcp";

const CHANGED: (&str, &[u8]) = ("McpChanged", br#"{"changed":true}"#);

/// The one member of a call's input that names its server.
#[derive(serde::Deserialize, Default)]
struct Target {
    id: String,
    /// The command line or address the owner's dialog showed, none for a call without one.
    #[serde(default)]
    reaches: String,
}

/// The refusal of a key too short for a server reached by address.
const KEY_SHORT: &str = "mcp_key_short";

/// Whether the owner's paste is a key that may not be held for the address the call names:
/// an agent is shown that server's replies with the key covered, which confirms guesses of a
/// short one. A command server's key is the agent's to read, so it may be any length.
fn too_short(input: &[u8], entry: &OwnerEntry) -> bool {
    let shown = serde_json::from_slice::<Target>(input).unwrap_or_default();
    let web = ["https://", "http://"];
    web.iter().any(|start| shown.reaches.starts_with(start))
        && entry.value.expose().len() < KEY_CHARS_MIN
}

/// The server a call is about. Input: the call's input. Output: its `id`, else empty.
pub(super) fn server_of(input: &[u8]) -> String {
    serde_json::from_slice::<Target>(input)
        .unwrap_or_default()
        .id
}

/// Runs one write of the host's own as the MCP plugin. Inputs: a writing connection, the
/// grants, the switches, the serving flag and the work. Output: its result, committed, or the
/// refusal, after which nothing is kept.
pub(super) fn as_mcp<T>(
    db: &mut Connection,
    grants: &'static Grants,
    switches: &HostSwitches,
    serving: &Arc<Serving>,
    work: impl FnOnce(&dyn sdk::Host, &HostEmits<'_, '_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let unstored = |_: rusqlite::Error| Refusal::Failed {
        code: STORE_FAILED.to_owned(),
    };
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(unstored)?;
    let done = {
        let log = serving::writing(&tx, serving);
        let at_ms = now_ms();
        let storage = StorageCaps::new(&log, at_ms);
        let providers = Providers {
            storage: &storage,
            ..Providers::NONE
        };
        let emits = HostEmits::bundled(&log, at_ms);
        let gateway = Gateway::new(grants, host_refusals(), switches);
        let done = work(&Bound::new(gateway.bind(PLUGIN), &providers), &emits)?;
        log.healthy().map_err(|_| Refusal::Failed {
            code: STORE_FAILED.to_owned(),
        })?;
        done
    };
    tx.commit().map_err(unstored)?;
    Ok(done)
}

/// Tells the screens a server changed, inside the write that changed it.
pub(super) fn told(emits: &HostEmits<'_, '_, '_>) {
    if emits.emitted(PLUGIN, &[CHANGED]).is_err() {
        eprintln!("host_mcp_change_untold");
    }
}

impl Dispatch {
    /// Runs one write of the host's own as the MCP plugin. Input: the work. Output: as
    /// [`as_mcp`].
    pub(super) fn as_mcp<T>(
        &self,
        work: impl FnOnce(&dyn sdk::Host, &HostEmits<'_, '_, '_>) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        as_mcp(&mut db, self.grants, &self.switches, &self.serving, work)
    }

    /// Every name a server's values may be stored under, each with whether it is saved.
    fn kept_keys(&self, id: &str) -> Vec<(String, bool)> {
        self.as_mcp(|host, _| Ok(crazyagent_plugin_mcp::kept(host, id)))
            .unwrap_or_default()
    }

    /// Reads each saved key of a server reached by address and records which are too short
    /// to be sent there, so the server's page says it before any agent starts. A value that
    /// can't be read is left as it was.
    pub(crate) fn measure_keys(&self) {
        let saved = self
            .as_mcp(|host, _| crazyagent_plugin_mcp::addressed(host))
            .unwrap_or_default();
        for (id, url, kept) in saved {
            let value = super::security::server_key(&self.security, &id, Some(&url), &kept);
            let Some(value) = value else {
                continue;
            };
            let short = value.expose().len() < KEY_CHARS_MIN;
            let noted = self.as_mcp(|host, emits| {
                if crazyagent_plugin_mcp::key_measured(host, &id, &kept, short)? {
                    told(emits);
                }
                Ok(())
            });
            if noted.is_err() {
                eprintln!("host_server_key_unmeasured");
            }
        }
    }

    /// Stores the owner's paste for one server's key: the write that readies it, the store of
    /// the value with no lock held, then the write that records it as saved. A value whose
    /// server changed meanwhile is deleted again. Inputs: as [`Self::call`]. Output: the
    /// reply.
    pub(super) fn save_server_key(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> Vec<u8> {
        let entry = turn.take_paste();
        if entry.as_ref().is_some_and(|entry| too_short(input, entry)) {
            let short = Refusal::Rejected {
                code: KEY_SHORT.to_owned(),
            };
            return reply(Err(short), true);
        }
        turn.store_later(entry.is_some());
        let store = secrets_of(&self.security, entry);
        let (answer, committed) = self.write(plugin, capability, input, confirmed, turn);
        let Some((caller, name)) = turn.wanted().filter(|_| committed) else {
            return answer;
        };
        match secrets::Provide::put_from_owner(&store, caller, name.clone()) {
            Ok(secret) => store.0.release(caller, secret.kernel_id()),
            Err(refusal) => return reply(Err(refusal), true),
        }
        let id = server_of(input);
        let kept = self.as_mcp(|host, emits| {
            crazyagent_plugin_mcp::key_stored(host, &id, &name)?;
            told(emits);
            Ok(())
        });
        match kept {
            Ok(()) => answer,
            Err(refusal) => {
                if matches!(refusal, Refusal::Rejected { .. }) && !forgotten(&store, caller, &name)
                {
                    eprintln!("host_server_key_left");
                }
                reply(Err(refusal), true)
            }
        }
    }

    /// Runs a call of [`DROPS_KEYS`], then deletes from the credential store, with no lock
    /// held, the values of the keys it removed or forgot. Inputs: as [`Self::call`].
    /// Output: the reply.
    pub(super) fn dropping_keys(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> Vec<u8> {
        let id = server_of(input);
        let before = self.kept_keys(&id);
        let (answer, committed) = self.write(plugin, capability, input, confirmed, turn);
        if !committed {
            return answer;
        }
        let after = self.kept_keys(&id);
        let store = secrets_of(&self.security, None);
        for (name, saved) in before {
            let held = after
                .iter()
                .any(|(left, still)| *left == name && (*still || !saved));
            if !held && !forgotten(&store, PLUGIN, &name) {
                eprintln!("host_server_key_left");
            }
        }
        answer
    }
}
