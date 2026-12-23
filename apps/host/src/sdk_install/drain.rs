use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use bus_gateway::{Gateway, Grants, Switches};
use kernel_storage::StorageError;
use kernel_storage::state_log::Clock;
use rusqlite::{Connection, TransactionBehavior};
use sdk::Refusal;
use sdk::generated::installer::{self, Ended, Serve as _};
use sdk::process;
use sdk_host::{Bound, Providers};

use super::programs::HostPrograms;
use super::{Counted, InstallCaps, Installs};
use crate::gateway::host_refusals;
use crate::sdk_emit::HostEmits;
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::serving::{self, Serving};
use crate::store;
use crate::switches::HostSwitches;
use crate::tick::Job;

#[cfg(all(test, unix))]
mod tests;

/// The plugin that serves the installer queue.
const INSTALLERS: &str = "installers";

/// The caller the served calls of a drain name: the host itself.
const HOST_CALLER: &str = "host";

const BEGIN: &str = "installer_drain_begin";
const COMMIT: &str = "installer_drain_commit";

/// What one drain needs: the store's one writer, its state root for the read connection the
/// install runs on, the grants, the plugin switches, the serving flag every write is fenced
/// by, the install provider and the program search that names each tool's pin.
pub struct Drain<'d> {
    pub writer: &'d Mutex<Connection>,
    pub state_root: &'d Path,
    pub grants: &'d Grants,
    pub switches: &'d dyn Switches,
    pub serving: &'d Arc<Serving>,
    pub process: &'d dyn process::Provide,
    pub programs: &'d dyn sdk::generated::programs::Provide,
}

/// Runs at most one queued harness install: takes the head in a short write, runs it on a
/// read connection outside the writer lock, then records it in a second short write.
/// Inputs: the drain's parts and the clock in milliseconds, read after the run. Output: the
/// result, none when nothing waits or the installer plugin is off, or the store's or the
/// plugin's refusal. A death between the two writes leaves the head started, and the next
/// drain runs it again.
///
/// # Errors
///
/// The refusal code of the store, the gateway or the plugin.
pub fn drain_once(
    drain: &Drain<'_>,
    now_ms: impl Fn() -> u64,
) -> Result<Option<Ended>, StorageError> {
    if !drain.switches.is_on(INSTALLERS) {
        return Ok(None);
    }
    let Some(_pending) = write(drain, now_ms(), &installer::TAKE, |host| {
        crazyagent_plugin_installers::INSTALLER.take(host, HOST_CALLER)
    })?
    else {
        return Ok(None);
    };
    let mut ended = run(drain, now_ms())?;
    ended.ended_ms = now_ms();
    let recorded = ended.clone();
    write(drain, now_ms(), &installer::FINISH, |host| {
        crazyagent_plugin_installers::INSTALLER.finish(host, HOST_CALLER, recorded)
    })?;
    Ok(Some(ended))
}

/// The drain as a job of the host tick: each run installs at most one queued item through
/// the pinned executor, and none once the host is stopping. Inputs: the store's writer, its
/// state root, the grants, the switches, the serving flag, the program search and the count
/// of running installs. Output: the job.
pub fn job(
    writer: Arc<Mutex<Connection>>,
    state_root: PathBuf,
    grants: &'static Grants,
    switches: HostSwitches,
    serving: Arc<Serving>,
    programs: HostPrograms,
    installs: Arc<Installs>,
) -> Job {
    Job::new("installer_drain", move || {
        if installs.closing() {
            return Ok(());
        }
        let drain = Drain {
            writer: &writer,
            state_root: &state_root,
            grants,
            switches: &switches,
            serving: &serving,
            process: &Counted(InstallCaps::HOST, &installs),
            programs: &programs,
        };
        drain_once(&drain, || Clock::System.now_ms()).map(|_| ())
    })
}

fn write<T>(
    drain: &Drain<'_>,
    at_ms: u64,
    capability: &'static sdk::Capability,
    call: impl FnOnce(&dyn sdk::Host) -> Result<T, Refusal>,
) -> Result<T, StorageError> {
    let mut db = drain.writer.lock().unwrap_or_else(PoisonError::into_inner);
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| StorageError(BEGIN.to_owned()))?;
    let log = serving::writing(&tx, drain.serving);
    let storage = StorageCaps::new(&log, at_ms);
    let emits = HostEmits::bundled(&log, at_ms);
    let gateway = Gateway::new(drain.grants, host_refusals(), drain.switches).with_emits(&emits);
    let providers = Providers {
        storage: &storage,
        ..Providers::NONE
    };
    let output = gateway
        .bind_for(INSTALLERS, capability, |caller| {
            call(&Bound::new(caller, &providers))
        })
        .map_err(refused)?;
    log.healthy()?;
    drop(log);
    tx.commit().map_err(|_| StorageError(COMMIT.to_owned()))?;
    Ok(output)
}

fn run(drain: &Drain<'_>, at_ms: u64) -> Result<Ended, StorageError> {
    let mut db = store::reader(drain.state_root)?;
    let tx = db
        .transaction()
        .map_err(|_| StorageError(BEGIN.to_owned()))?;
    let log = HostLog::reading(&tx);
    let storage = StorageCaps::new(&log, at_ms);
    let gateway = Gateway::new(drain.grants, host_refusals(), drain.switches);
    let providers = Providers {
        storage: &storage,
        process: drain.process,
        programs: drain.programs,
        ..Providers::NONE
    };
    let ended = gateway
        .bind_for(INSTALLERS, &installer::RUN, |caller| {
            crazyagent_plugin_installers::INSTALLER
                .run(&Bound::new(caller, &providers), HOST_CALLER)
        })
        .map_err(refused)?;
    log.healthy()?;
    Ok(ended)
}

fn refused(refusal: Refusal) -> StorageError {
    match refusal {
        Refusal::Failed { code } | Refusal::Rejected { code } => StorageError(code),
        Refusal::NotGranted { .. } | Refusal::TierTooHigh { .. } | Refusal::PluginOff { .. } => {
            StorageError("installer_drain_refused".to_owned())
        }
    }
}
