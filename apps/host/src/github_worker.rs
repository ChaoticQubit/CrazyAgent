//! The host's writes to the GitHub sign-in's rows.

use std::sync::{Arc, Mutex, PoisonError};

use bus_gateway::{Gateway, Grants, Switches};
use crazyagent_plugin_github::{GITHUB, UNWANTED_JOB};
use kernel_storage::StorageError;
use kernel_storage::state_log::Clock;
use rusqlite::{Connection, TransactionBehavior};
use sdk::generated::github::{self, Ended, Serve as _};
use sdk::{Capability, Refusal};
use sdk_host::{Bound, Providers};

use crate::gateway::host_refusals;
use crate::sdk_emit::HostEmits;
use crate::sdk_storage::StorageCaps;
use crate::serving::{self, Serving};

/// The plugin that serves the sign-in.
const PLUGIN: &str = "github";

/// The caller the served calls name: the host itself.
const HOST_CALLER: &str = "host";

/// What every call needs: the store's writer, the grants, the plugin switches and the serving
/// flag every write is fenced by.
pub(crate) struct Parts<'a> {
    pub(crate) writer: &'a Mutex<Connection>,
    pub(crate) grants: &'a Grants,
    pub(crate) switches: &'a dyn Switches,
    pub(crate) serving: &'a Arc<Serving>,
}

/// Queues the deletion of a token that no sign-in and no account wants. Input: the parts.
/// Output: nothing.
///
/// # Errors
///
/// The refusal code of the store, the gateway or the plugin.
pub(crate) fn delete_unwanted(parts: &Parts<'_>) -> Result<(), StorageError> {
    let ended = Ended {
        job: UNWANTED_JOB.to_owned(),
        project: None,
        code: None,
        output: Vec::new(),
        ended_ms: 0,
    };
    finish(parts, ended)
}

/// Cancels the sign-in under way. Input: the parts. Output: nothing.
///
/// # Errors
///
/// The refusal code of the store, the gateway or the plugin.
pub(crate) fn cancel(parts: &Parts<'_>) -> Result<(), StorageError> {
    write(parts, &github::CANCEL_SIGN_IN, |host| {
        GITHUB.cancel_sign_in(host, HOST_CALLER)
    })
}

fn finish(parts: &Parts<'_>, ended: Ended) -> Result<(), StorageError> {
    write(parts, &github::FINISH, |host| {
        GITHUB.finish(host, HOST_CALLER, ended)
    })
}

/// Makes one call in a short write of its own. Only the plugin's rows and events are
/// provided, so nothing made here can reach the secret store or the network.
fn write<T>(
    parts: &Parts<'_>,
    capability: &'static Capability,
    call: impl FnOnce(&dyn sdk::Host) -> Result<T, Refusal>,
) -> Result<T, StorageError> {
    let mut db = parts.writer.lock().unwrap_or_else(PoisonError::into_inner);
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| StorageError(BEGIN.to_owned()))?;
    let log = serving::writing(&tx, parts.serving);
    let at_ms = Clock::System.now_ms();
    let storage = StorageCaps::new(&log, at_ms);
    let emits = HostEmits::bundled(&log, at_ms);
    let providers = Providers {
        storage: &storage,
        ..Providers::NONE
    };
    let answered = Gateway::new(parts.grants, host_refusals(), parts.switches)
        .with_emits(&emits)
        .bind_for(PLUGIN, capability, |caller| {
            call(&Bound::new(caller, &providers))
        })
        .map_err(refused)?;
    log.healthy()?;
    drop(log);
    tx.commit().map_err(|_| StorageError(COMMIT.to_owned()))?;
    Ok(answered)
}

const BEGIN: &str = "github_worker_begin";
const COMMIT: &str = "github_worker_commit";

fn refused(refusal: Refusal) -> StorageError {
    match refusal {
        Refusal::Failed { code } | Refusal::Rejected { code } => StorageError(code),
        Refusal::NotGranted { .. } | Refusal::TierTooHigh { .. } | Refusal::PluginOff { .. } => {
            StorageError("github_worker_refused".to_owned())
        }
    }
}
