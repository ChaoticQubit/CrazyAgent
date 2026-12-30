//! The host's side of the GitHub sign-in: one thread that carries each queued job through
//! while the owner is in the browser, and the writes of the sign-in's rows. The secret store
//! and the network are reached only while a job runs, on a read connection that holds no
//! write lock.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bus_gateway::{Gateway, Grants, Switches};
use crazyagent_plugin_github::{GITHUB, PASTE_SETTLED_JOB};
use kernel_storage::StorageError;
use kernel_storage::fs_home::home;
use kernel_storage::state_log::Clock;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use sdk::generated::github::{self, CloneState, Ended, Serve as _, SignInState, Status, Work};
use sdk::generated::storage;
use sdk::{Capability, Refusal};
use sdk_host::{Bound, Providers};

use crate::browser::{Browser, system_browser};
use crate::daemon::dispatch::{self, Security};
use crate::gateway::{bundled_grants, host_refusals};
use crate::git_publish::{self, GitPublish};
use crate::git_remote::{self, GitRemote, Setup};
use crate::sdk_emit::HostEmits;
use crate::sdk_install::Installs;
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

/// The pause between two tries of a write or an open that the store refused.
const RETRY: Duration = Duration::from_secs(1);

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
    installs: Arc<Installs>,
    cloning: Cloning,
}

/// Makes a job's clone setup from the state folder and the saved projects folder.
type Cloning = Box<dyn Fn(&Path, Option<PathBuf>) -> Setup + Send + Sync>;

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
            installs: Arc::default(),
            cloning: Box::new(Setup::github),
        }
    }

    /// Clones as a test says. Production has no way to change where a clone comes from.
    #[cfg(all(test, target_os = "macos"))]
    fn cloning_with(mut self, cloning: Cloning) -> Self {
        self.cloning = cloning;
        self
    }

    /// Follows the owner's switches as the host's calls do. Input: the shared switches.
    /// Output: the worker.
    fn switched_by(self, switches: HostSwitches) -> Self {
        Self { switches, ..self }
    }

    /// Counts this worker's clones in `installs`, which a stopping host asks about. Input:
    /// the count. Output: the worker.
    fn counting(mut self, installs: Arc<Installs>) -> Self {
        self.installs = installs;
        self
    }

    /// The projects folder as saved now, when one is, and whether a move of it is on
    /// record, both read from one view of the store.
    fn projects_home(&self) -> Result<(Option<PathBuf>, bool), StorageError> {
        let mut db = store::reader(&self.state_root)?;
        let tx = db
            .transaction()
            .map_err(|_| StorageError(BEGIN.to_owned()))?;
        Ok((home::home(&tx)?, home::pending(&tx)?.is_some()))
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
        if !self.switches.is_on(PLUGIN) {
            return Ok(());
        }
        self.record_placed(now_ms());
        if !self.due(now_ms())? {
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
        if !self.commit(&ended) {
            return Ok(());
        }
        git_remote::forget_placed(&self.state_root);
        if starting {
            self.open_page()?;
        }
        Ok(())
    }

    /// Records how a job ended, trying again until it commits or the host stops. Output:
    /// whether it committed.
    fn commit(&self, ended: &Ended) -> bool {
        self.serving
            .until_done(
                RETRY,
                || finish(&self.parts(), ended.clone()),
                |error| eprintln!("host_github_job_unrecorded {}", error.0),
            )
            .is_some()
    }

    /// Records as done a clone that was put in place while its end was not recorded, which
    /// is what a host stopped in between leaves. Input: the clock in milliseconds.
    fn record_placed(&self, now_ms: u64) {
        let Some((job, folder)) = git_remote::placed(&self.state_root) else {
            return;
        };
        let ended = Ended {
            job,
            project: None,
            code: None,
            output: serde_json::json!({ "folder": folder })
                .to_string()
                .into_bytes(),
            ended_ms: now_ms,
        };
        if self.commit(&ended) {
            git_remote::forget_placed(&self.state_root);
        }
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
        let (home, moving) = self.projects_home()?;
        let stopping = || !self.serving.is_on();
        let storage = EachRead {
            db: RefCell::new(store::reader(&self.state_root)?),
            at_ms: Clock::System.now_ms(),
        };
        let job = work.job.clone();
        #[cfg(unix)]
        let root_of = git_publish::saved_projects(&self.state_root);
        #[cfg(unix)]
        let publish = GitPublish::host(&root_of, &self.installs, &stopping);
        #[cfg(not(unix))]
        let publish = GitPublish;
        dispatch::lend(&self.security, |secrets, net| {
            let remote = GitRemote::new(
                &secrets.0,
                (self.cloning)(&self.state_root, home),
                &self.installs,
                &stopping,
            )
            .for_job(&job)
            .while_home_moves(moving);
            let providers = Providers {
                storage: &storage,
                secrets,
                net,
                git_remote: &remote,
                git_publish: &publish,
                ..Providers::NONE
            };
            Gateway::new(self.grants, host_refusals(), &self.switches)
                .bind_for(PLUGIN, &github::RUN, |caller| {
                    GITHUB.run(&Bound::new(caller, &providers), HOST_CALLER, work)
                })
                .map_err(refused)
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

/// The storage of a running job: each call reads in a transaction of its own, so no read
/// of the store stays open while the job waits on the secret store, the network or git, and
/// the store's log can be emptied meanwhile. A write is refused as on any read.
struct EachRead {
    db: RefCell<Connection>,
    at_ms: u64,
}

impl EachRead {
    fn read<T>(
        &self,
        call: impl FnOnce(&StorageCaps<'_, '_, '_>) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let mut db = self.db.borrow_mut();
        let tx = db.transaction().map_err(|_| Refusal::Failed {
            code: BEGIN.to_owned(),
        })?;
        call(&StorageCaps::new(&HostLog::reading(&tx), self.at_ms))
    }
}

impl storage::Provide for EachRead {
    fn get(&self, caller: &'static str, key: String) -> Result<Option<Vec<u8>>, Refusal> {
        self.read(|storage| storage.get(caller, key))
    }

    fn put(&self, caller: &'static str, key: String, value: Vec<u8>) -> Result<(), Refusal> {
        self.read(|storage| storage.put(caller, key, value))
    }

    fn remove(&self, caller: &'static str, key: String) -> Result<bool, Refusal> {
        self.read(|storage| storage.remove(caller, key))
    }

    fn keys(
        &self,
        caller: &'static str,
        after: Option<String>,
    ) -> Result<storage::KeyPage, Refusal> {
        self.read(|storage| storage.keys(caller, after))
    }
}

/// Whether a clone is queued or running, as the plugin says it; none is while the plugin is
/// off. Inputs: a view of the store and the switches.
///
/// # Errors
///
/// The refusal code of the gateway or the plugin.
pub(crate) fn clone_under_way(
    tx: &Transaction<'_>,
    switches: &dyn Switches,
) -> Result<bool, StorageError> {
    if !switches.is_on(PLUGIN) {
        return Ok(false);
    }
    let log = HostLog::reading(tx);
    let storage = StorageCaps::new(&log, Clock::System.now_ms());
    let providers = Providers {
        storage: &storage,
        ..Providers::NONE
    };
    let status = Gateway::new(bundled_grants(), host_refusals(), switches)
        .bind_for(PLUGIN, &github::CLONE_STATUS, |caller| {
            GITHUB.clone_status(&Bound::new(caller, &providers), HOST_CALLER)
        })
        .map_err(refused)?;
    Ok(status.state == CloneState::Running)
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
/// leaves is what a crash leaves, which the next host finishes. What an unfinished clone
/// left is removed before the first job. A paste a stopped host left
/// behind is settled before the first job; while the store refuses that, pastes are held and
/// the thread tries again. Input: the worker. Output: the thread's handle.
pub(crate) fn spawn(worker: Worker) -> std::thread::JoinHandle<()> {
    let settled = !worker.switches.is_on(PLUGIN) || settle_paste(&worker.parts(), true).is_ok();
    worker.serving.hold_pastes(!settled);
    std::thread::spawn(move || {
        git_remote::sweep_at_start(&worker.state_root);
        git_publish::sweep_at_start(&worker.state_root);
        if !settled {
            if !settle_paste_until_stopped(&worker.parts(), true) {
                return;
            }
            worker.serving.hold_pastes(false);
        }
        while worker.serving.wait(EVERY) {
            if let Err(error) = worker.pass(&|| Clock::System.now_ms()) {
                eprintln!("host_github_worker_failed {}", error.0);
            }
        }
    })
}

/// Starts the worker of the host over a write connection of its own. While the store will
/// not open, pastes are held and a thread of its own tries again until the host stops, so
/// this returns at once. Inputs: the state folder, the serving flag, the dispatcher's secret
/// store, egress and capture rules and the count a stop asks about. Output: nothing.
pub(crate) fn start(
    state_root: &Path,
    serving: &Arc<Serving>,
    security: Arc<Security>,
    installs: Arc<Installs>,
    switches: HostSwitches,
) {
    let grants = bundled_grants();
    match store::open(state_root) {
        Ok(writer) => drop(spawn(
            Worker::new(state_root, writer, grants, serving, security)
                .counting(installs)
                .switched_by(switches),
        )),
        Err(error) => {
            eprintln!("host_github_worker_unavailable {}", error.0);
            serving.hold_pastes(true);
            let state_root = state_root.to_path_buf();
            let serving = Arc::clone(serving);
            std::thread::spawn(move || {
                while serving.wait(RETRY) {
                    if let Ok(writer) = store::open(&state_root) {
                        let worker = Worker::new(&state_root, writer, grants, &serving, security);
                        drop(spawn(worker.counting(installs).switched_by(switches)));
                        return;
                    }
                }
            });
        }
    }
}

/// Calls [`settle_paste`] until it commits or the host stops, pausing between tries with the
/// writer free. Inputs: as [`settle_paste`]. Output: whether it committed.
pub(crate) fn settle_paste_until_stopped(parts: &Parts<'_>, stored: bool) -> bool {
    parts
        .serving
        .until_done(
            RETRY,
            || settle_paste(parts, stored),
            |error| eprintln!("host_github_paste_unsettled {}", error.0),
        )
        .is_some()
}

/// Ends the wait for a paste's write, one a stopped host left behind included, and queues
/// the deletion of a token that no sign-in and no account wants. Inputs: the parts and
/// whether the write kept the token. Output: nothing.
///
/// # Errors
///
/// The refusal code of the store, the gateway or the plugin.
fn settle_paste(parts: &Parts<'_>, stored: bool) -> Result<(), StorageError> {
    let ended = Ended {
        job: PASTE_SETTLED_JOB.to_owned(),
        project: None,
        code: (!stored).then(|| "github_token_unsaved".to_owned()),
        output: Vec::new(),
        ended_ms: 0,
    };
    finish(parts, ended)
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
