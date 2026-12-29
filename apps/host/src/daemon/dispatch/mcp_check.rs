use std::path::PathBuf;
use std::sync::Arc;

use bus_gateway::Confirmed;
use sdk::Refusal;

use super::mcp_keys::{as_mcp, told};
use super::paste::Turn;
use super::security::server_key;
use super::{Dispatch, Security};
use crate::agents::server_check::{CHECK_TIME, Start, check};
use crate::layout::{HostLayout, installed_layout};
use crate::store;
use crate::switches::HostSwitches;

/// The call that has a server started once and asked for its tools.
pub(super) const CHECK: &str = "mcp.check";

const NO_KEY: &str = "a key it needs is not saved";
const NO_SANDBOX: &str = "the sandbox for the check could not be set up";

/// Starts the server a check took, with its saved values, holding no lock. Inputs: the
/// secrets, the layout, the server and what was taken. Output: its tools, or why not.
fn started(
    security: &Security,
    layout: Option<&HostLayout>,
    id: &str,
    taken: &crazyagent_plugin_mcp::Taken,
) -> Result<Vec<String>, String> {
    let mut keys = Vec::new();
    for (name, kept) in &taken.keys {
        let value = kept
            .as_deref()
            .and_then(|kept| server_key(security, id, kept));
        keys.push((name.clone(), value.ok_or(NO_KEY)?));
    }
    let mut words = taken.runs.iter();
    let program = words.next().map(PathBuf::from).ok_or(NO_SANDBOX)?;
    let start = Start {
        program,
        args: words.cloned().collect(),
        keys,
    };
    let layout = layout.ok_or(NO_SANDBOX)?;
    Ok(check(layout, &start, CHECK_TIME)?)
}

impl Dispatch {
    /// Runs mcp.check: the write that marks the server, then the start of the server on a
    /// thread of its own, which records what it found. Inputs: as [`Self::call`]. Output:
    /// the reply to the mark.
    pub(super) fn check_server(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
        turn: &Turn,
    ) -> Vec<u8> {
        let (answer, committed) = self.write(plugin, capability, input, confirmed, turn);
        if !committed {
            return answer;
        }
        let id = serde_json::from_slice::<serde_json::Value>(input)
            .ok()
            .and_then(|input| input["id"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let taken = self.as_mcp(|host, _| Ok(crazyagent_plugin_mcp::taken(host, &id)));
        let Ok(Some(taken)) = taken else {
            return answer;
        };
        let security = Arc::clone(&self.security);
        let serving = Arc::clone(&self.serving);
        let state_root = self.state_root.clone();
        let grants = self.grants;
        let layout = installed_layout();
        std::thread::spawn(move || {
            let found = started(&security, layout.as_ref(), &id, &taken);
            let kept = store::open(&state_root).map_err(|_| ()).and_then(|mut db| {
                let switches = HostSwitches::load(&db);
                as_mcp(&mut db, grants, &switches, &serving, |host, emits| {
                    crazyagent_plugin_mcp::checked(host, &id, taken.version, found)?;
                    told(emits);
                    Ok(())
                })
                .map_err(|_: Refusal| ())
            });
            if kept.is_err() {
                eprintln!("host_server_check_unkept");
            }
        });
        answer
    }

    /// Ends every check a stopped host left running, before any call is served.
    pub(crate) fn abandon_checks(&self) {
        let ended = self.as_mcp(|host, _| crazyagent_plugin_mcp::abandon_checks(host));
        if ended.is_err() {
            eprintln!("host_server_checks_left");
        }
    }
}
