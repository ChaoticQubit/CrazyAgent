//! The host's side of the GitHub sign-in: one thread that carries each queued job through
//! while the owner is in the browser, and the writes of the sign-in's rows. The secret store
//! and the network are reached only while a job runs, on a read connection that holds no
//! write lock.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bus_gateway::{Gateway, Grants, Switches};
use crazyagent_plugin_github::{GITHUB, UNWANTED_JOB};
use kernel_storage::StorageError;
use kernel_storage::state_log::Clock;
use rusqlite::{Connection, TransactionBehavior};
use sdk::generated::github::{self, Ended, Serve as _, SignInState, Status, Work};
use sdk::{Capability, Refusal};
use sdk_host::{Bound, Providers};

use crate::agents::{Browser, system_browser};
use crate::daemon::dispatch::{self, Security};
use crate::gateway::{bundled_grants, host_refusals};
use crate::sdk_emit::HostEmits;
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::serving::{self, Serving};
use crate::store;
use crate::switches::HostSwitches;

#[cfg(test)]
mod tests;

/// The plugin that serves the sign-in.
const PLUGIN: &str = "github";

/// The caller the served calls name: the host itself.
const HOST_CALLER: &str = "host";

/// How often the queue is looked at.
const EVERY: Duration = Duration::from_secs(1);

/// What every call needs: the store's writer, the grants, the plugin switches and the serving
/// flag every write is fenced by.
pub(crate) struct Parts<'a> {
    pub(crate) writer: &'a Mutex<Connection>,
    pub(crate) grants: &'a Grants,
    pub(crate) switches: &'a dyn Switches,
    pub(crate) serving: &'a Arc<Serving>,
}

/// What the worker's thread owns. Taking it by value in [`spawn`] makes one thread run one
/// job at a time, which is what keeps a job that ends after a cancel from leaving a secret.
pub(crate) struct Worker {
    state_root: PathBuf,
    writer: Mutex<Connection>,
    grants: &'static Grants,
    switches: HostSwitches,
    serving: Arc<Serving>,
    security: Arc<Security>,
    browser: Browser,
}

impl Worker {
    /// The worker of one host. Inputs: the state folder, a write connection of its own, the
    /// grants, the serving flag and the secret store, egress and capture rules. Output: the
    /// worker.
    pub(crate) fn new(
        state_root: &Path,
        writer: Connection,
        grants: &'static Grants,
        serving: &Arc<Serving>,
        security: Arc<Security>,
    ) -> Self {
        Self {
            state_root: state_root.to_path_buf(),
            switches: HostSwitches::load(&writer),
            writer: Mutex::new(writer),
            grants,
            serving: Arc::clone(serving),
            security,
            browser: system_browser(),
        }
    }

    fn parts(&self) -> Parts<'_> {
        Parts {
            writer: &self.writer,
            grants: self.grants,
            switches: &self.switches,
            serving: &self.serving,
        }
    }

    /// Carries the job that is due, if any, through: taken in a short write, run outside the
    /// write lock and recorded in a second short write. Input: the clock in milliseconds.
    /// Output: nothing.
    ///
    /// # Errors
    ///
    /// The refusal code of the store, the gateway or the plugin.
    pub(crate) fn pass(&self, now_ms: &dyn Fn() -> u64) -> Result<(), StorageError> {
        if !self.switches.is_on(PLUGIN) || !self.due(now_ms())? {
            return Ok(());
        }
        let now = now_ms();
        let Some(work) = write(&self.parts(), &github::TAKE, |host| {
            GITHUB.take(host, HOST_CALLER, now)
        })?
        else {
            return Ok(());
        };
        let starting = self.status()?.state == SignInState::Starting;
        let mut ended = self.run(work)?;
        ended.ended_ms = now_ms();
        finish(&self.parts(), ended)?;
        if starting {
            self.open_page()?;
        }
        Ok(())
    }

    /// Opens GitHub's page for the code a sign-in has just been given. An address that is not
    /// GitHub's own is left unopened.
    fn open_page(&self) -> Result<(), StorageError> {
        let status = self.status()?;
        if status.state == SignInState::Waiting
            && let Some(url) = status.url.filter(|url| githubs_own(url))
        {
            (self.browser)(&url);
        }
        Ok(())
    }

    fn status(&self) -> Result<Status, StorageError> {
        self.reading(|log| {
            let storage = StorageCaps::new(log, Clock::System.now_ms());
            let providers = Providers {
                storage: &storage,
                ..Providers::NONE
            };
            Gateway::new(self.grants, host_refusals(), &self.switches)
                .bind_for(PLUGIN, &github::STATUS, |caller| {
                    GITHUB.status(&Bound::new(caller, &providers), HOST_CALLER)
                })
                .map_err(refused)
        })
    }

    /// Whether a job is due, found without the write lock: taking one saves a row, which a
    /// read connection's log refuses, so only an empty queue answers.
    fn due(&self, now_ms: u64) -> Result<bool, StorageError> {
        self.reading(|log| {
            let storage = StorageCaps::new(log, now_ms);
            let providers = Providers {
                storage: &storage,
                ..Providers::NONE
            };
            let looked = Gateway::new(self.grants, host_refusals(), &self.switches).bind_for(
                PLUGIN,
                &github::TAKE,
                |caller| GITHUB.take(&Bound::new(caller, &providers), HOST_CALLER, now_ms),
            );
            Ok(!matches!(looked, Ok(None)))
        })
    }

    /// Runs a job's secret store and network calls on a read connection.
    fn run(&self, work: Work) -> Result<Ended, StorageError> {
        self.reading(|log| {
            let storage = StorageCaps::new(log, Clock::System.now_ms());
            dispatch::lend(&self.security, |secrets, net| {
                let providers = Providers {
                    storage: &storage,
                    secrets,
                    net,
                    ..Providers::NONE
                };
                Gateway::new(self.grants, host_refusals(), &self.switches)
                    .bind_for(PLUGIN, &github::RUN, |caller| {
                        GITHUB.run(&Bound::new(caller, &providers), HOST_CALLER, work)
                    })
                    .map_err(refused)
            })
        })
    }

    fn reading<T>(
        &self,
        call: impl FnOnce(&HostLog<'_, '_>) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        let mut db = store::reader(&self.state_root)?;
        let tx = db
            .transaction()
            .map_err(|_| StorageError(BEGIN.to_owned()))?;
        call(&HostLog::reading(&tx))
    }
}

/// Whether an address is a page of github.com over https, with no user and no other port.
fn githubs_own(address: &str) -> bool {
    url::Url::parse(address).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
    })
}

/// Runs the worker on a thread of its own until the host stops. The host does not wait for
/// it: a job stuck in the secret store or the network must not hold a stop up, and what it
/// leaves is what a crash leaves, which the next host finishes. Input: the worker. Output:
/// the thread's handle.
pub(crate) fn spawn(worker: Worker) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        if worker.switches.is_on(PLUGIN)
            && let Err(error) = delete_unwanted(&worker.parts())
        {
            eprintln!("host_github_worker_failed {}", error.0);
        }
        while worker.serving.wait(EVERY) {
            if let Err(error) = worker.pass(&|| Clock::System.now_ms()) {
                eprintln!("host_github_worker_failed {}", error.0);
            }
        }
    })
}

/// Starts the worker of the host over a write connection of its own. Inputs: the state
/// folder, the serving flag and the dispatcher's secret store, egress and capture rules.
/// Output: nothing.
///
/// # Errors
///
/// The store's refusal to open.
pub(crate) fn start(
    state_root: &Path,
    serving: &Arc<Serving>,
    security: Arc<Security>,
) -> Result<(), StorageError> {
    let writer = store::open(state_root)?;
    let grants = bundled_grants();
    drop(spawn(Worker::new(
        state_root, writer, grants, serving, security,
    )));
    Ok(())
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
