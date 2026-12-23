//! The host's write requests of the workflow runtime: one transaction holding its records and
//! its events, and the resume of the announces a run still owes.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bus_gateway::{Gateway, Switches};
use crazyagent_plugin_workflow::serve;
use rusqlite::{Connection, ErrorCode, TransactionBehavior};
use sdk::generated::workflow;
use sdk::{Capability, Refusal};
use sdk_host::{Bound, Providers};

use crate::gateway::{bundled_grants, host_refusals};
use crate::sdk_emit::HostEmits;
use crate::sdk_questions::{QuestionsCaps, Runs};
use crate::sdk_storage::StorageCaps;
use crate::serving::{self, Serving};
use crate::session::STORE_FAILED;
use crate::workflow_graphs::{Graphs, WORKFLOW_PLUGIN};

#[cfg(test)]
mod tests;

/// The refusal of a write another writer kept waiting past the connection's busy wait.
pub const STORE_BUSY: &str = "host_store_busy";

/// A refusal of the host's own, with a fixed code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

/// Runs one write request of the workflow runtime in one immediate transaction, as the
/// workflow plugin serving a capability: its records and events commit together when the
/// request is accepted and the log is healthy, and not at all otherwise. Inputs: the
/// store's writer, the plugin switches, the serving flag that fences the write, the served
/// capability and the request. Output: the request's result.
///
/// # Errors
///
/// The request's refusal, [`STORE_BUSY`], or `host_store_failed`.
pub(crate) fn write<T>(
    db: &mut Connection,
    switches: &dyn Switches,
    serving: &Arc<Serving>,
    capability: &'static Capability,
    request: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    write_as(WORKFLOW_PLUGIN, db, switches, serving, capability, request)
}

/// [`write`] as another plugin serving a capability of its own.
///
/// # Errors
///
/// As [`write`].
pub(crate) fn write_as<T>(
    plugin: &'static str,
    db: &mut Connection,
    switches: &dyn Switches,
    serving: &Arc<Serving>,
    capability: &'static Capability,
    request: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy) => failed(STORE_BUSY),
            _ => failed(STORE_FAILED),
        })?;
    let result = {
        let log = serving::writing(&tx, serving);
        let at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
            });
        let storage = StorageCaps::new(&log, at_ms);
        let emits = HostEmits::bundled(&log, at_ms);
        let gateway = Gateway::new(bundled_grants(), host_refusals(), switches).with_emits(&emits);
        let runs = Runs {
            grants: bundled_grants(),
            switches,
            graphs: &Graphs,
        };
        let questions = QuestionsCaps::new(&log, at_ms, runs);
        let providers = Providers {
            questions: &questions,
            storage: &storage,
            workflow_graphs: &Graphs,
            ..Providers::NONE
        };
        let result = gateway.bind_for(plugin, capability, |caller| {
            request(&Bound::new(caller, &providers))
        });
        log.healthy().map_err(|_| failed(STORE_FAILED))?;
        result
    }?;
    tx.commit().map_err(|_| failed(STORE_FAILED))?;
    Ok(result)
}

/// Sends what every pending run owes, as `workflow.resume`. A workflow plugin the owner
/// turned off and a store another writer holds are left for the next call. Inputs: the
/// store's writer, the switches and the serving flag. Output: how many runs still owe.
///
/// # Errors
///
/// The plugin's, the gateway's or the store's refusal.
pub fn resume(
    db: &mut Connection,
    switches: &dyn Switches,
    serving: &Arc<Serving>,
) -> Result<u32, Refusal> {
    if !switches.is_on(WORKFLOW_PLUGIN) {
        return Ok(0);
    }
    match write(db, switches, serving, &workflow::RESUME, |host| {
        serve::resume(host)
    }) {
        Err(Refusal::Failed { code }) if code == STORE_BUSY => Ok(0),
        result => result,
    }
}
