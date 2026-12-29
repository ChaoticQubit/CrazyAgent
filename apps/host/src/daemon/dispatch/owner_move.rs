//! Moving or copying a project kept elsewhere into the projects folder. The move is on
//! record before the disk changes and until everything that named the old folder names the
//! new one, so a host that ends part way finishes it at its next start. Nothing here deletes
//! a file of the owner's.

use super::Dispatch;
use crate::agents::AgentCaps;
use crate::agents::project_move::relink;
use crate::daemon::requests::refused;
use crate::sdk_install::{HOST_STOPPING, Task};
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::serving::{self, Serving};
use crate::switches::HostSwitches;
use crate::workflow_host;
use kernel_storage::StorageError;
use kernel_storage::fs_home::home::{self, MoveMode, ProjectPending};
use kernel_storage::fs_home::landing::{self, FolderMark, MoveEnd, landed};
use kernel_storage::fs_home::move_dir::{MoveRefusal, move_into};
use kernel_storage::fs_home::{add, watch};
use rusqlite::{Connection, TransactionBehavior};
use sdk::generated::projects::{self, ProjectsChanged};
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The longest a request waits for a copy before it answers that the copy goes on.
const COPY_WAIT: Duration = Duration::from_secs(5);

/// The steps that finish a move whose folder has landed, in order. Each may run again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Records,
    Links,
    Policy,
    Record,
}

impl Step {
    pub(super) const ALL: [Step; 4] = [Step::Records, Step::Links, Step::Policy, Step::Record];
}

/// The code of a folder at its target whose finishing steps are not all done.
const UNFINISHED: &str = "projects_move_unfinished";

fn store_failed(_: StorageError) -> &'static str {
    crate::session::STORE_FAILED
}

/// How a move on record was settled: none was, its folder had landed and it is finished, or
/// the folder had not and the named project stays where it was.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Settled {
    Nothing,
    Finished(String),
    Stayed(String),
}

/// Puts a move on record, before the disk changes. A folder that will be renamed is on record
/// with it; a copy's is once it is about to take its name.
pub(super) fn record(
    db: &mut Connection,
    project: &str,
    origin: PathBuf,
    target: PathBuf,
    mode: MoveMode,
) -> Result<ProjectPending, &'static str> {
    let exchange = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_millis()).ok())
        .ok_or("projects_move_failed")?;
    let pending = ProjectPending {
        request: format!("move-{exchange}"),
        exchange,
        project: project.to_owned(),
        origin,
        target,
        mode,
    };
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| crate::session::STORE_FAILED)?;
    home::record_project_pending(&tx, &pending).map_err(|_| "projects_move_busy")?;
    if mode == MoveMode::Move {
        let mark = FolderMark::of(&pending.origin).ok_or("projects_move_missing")?;
        landing::record(&tx, exchange, &mark).map_err(store_failed)?;
    }
    tx.commit().map_err(|_| crate::session::STORE_FAILED)?;
    Ok(pending)
}

/// Moves or copies the folder of a move on record to its target.
pub(super) fn land(db: &Connection, home: &Path, pending: &ProjectPending) -> Result<(), String> {
    let name = pending
        .target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("projects_move_failed")?;
    if pending.mode == MoveMode::Copy {
        let source = add::Source {
            path: pending.origin.clone(),
            name: name.to_owned(),
        };
        return add::copy_for_move(home, &source, pending.exchange, &|mark| {
            landing::record(db, pending.exchange, &mark)
        })
        .map_err(|refusal| refusal.0);
    }
    move_into(home, &pending.origin, name).map_err(|refusal| {
        let code = match refusal {
            MoveRefusal::Scope => "projects_move_failed",
            MoveRefusal::Link => "projects_move_link",
            MoveRefusal::Owner => "projects_move_owner",
            MoveRefusal::Exists => "projects_move_exists",
            MoveRefusal::CrossVolume => "projects_move_cross_volume",
            MoveRefusal::Failed(step) => {
                eprintln!("projects_move_failed step={step}");
                "projects_move_failed"
            }
        };
        code.to_owned()
    })
}

/// Runs one finishing step of a landed move.
pub(super) fn step(
    step: Step,
    db: &mut Connection,
    agents: &AgentCaps,
    serving: &Arc<Serving>,
    pending: &ProjectPending,
) -> Result<(), &'static str> {
    let ProjectPending {
        project,
        origin,
        target,
        exchange,
        ..
    } = pending;
    match step {
        Step::Records => agents.repoint(project, origin, target),
        Step::Links => relink(origin, target),
        Step::Policy | Step::Record => {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| crate::session::STORE_FAILED)?;
            if step == Step::Policy {
                let log = serving::writing(&tx, serving);
                let storage = StorageCaps::new(&log, super::now_ms());
                crate::project_policy::repoint(&storage, project, origin, target)
                    .map_err(|_| "projects_move_policy_failed")?;
                log.healthy().map_err(|_| crate::session::STORE_FAILED)?;
            } else {
                add::drop_place(&tx, origin).map_err(|_| crate::session::STORE_FAILED)?;
                home::clear_project_pending(&tx, *exchange)
                    .map_err(|_| crate::session::STORE_FAILED)?;
            }
            tx.commit().map_err(|_| crate::session::STORE_FAILED)
        }
    }
}

fn clear(db: &mut Connection, pending: &ProjectPending) -> Result<(), &'static str> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| crate::session::STORE_FAILED)?;
    home::clear_project_pending(&tx, pending.exchange).map_err(|_| crate::session::STORE_FAILED)?;
    tx.commit().map_err(|_| crate::session::STORE_FAILED)
}

/// Ends a move on record by what the disk shows: finished when its own folder is at the
/// target, else forgotten with what a stopped copy left, and the project still where it was.
/// No copy may be running. A step that fails leaves the move on record for another try.
pub(super) fn settle(
    db: &mut Connection,
    agents: &AgentCaps,
    serving: &Arc<Serving>,
) -> Result<Settled, &'static str> {
    let Some(pending) = home::project_pending(db).map_err(store_failed)? else {
        return Ok(Settled::Nothing);
    };
    if !landed(db, &pending).map_err(store_failed)? {
        if let Some(home) = pending.target.parent() {
            add::sweep_move(home, pending.exchange);
        }
        clear(db, &pending)?;
        return Ok(Settled::Stayed(pending.project));
    }
    for next in Step::ALL {
        step(next, db, agents, serving, &pending).map_err(|code| {
            eprintln!("projects_move_step_failed step={next:?} code={code}");
            UNFINISHED
        })?;
    }
    Ok(Settled::Finished(pending.project))
}

/// Carries out a move on record. A refusal leaves the project where it was and nothing on
/// record, but for [`UNFINISHED`], when the folder landed and a finishing step failed.
fn carry_out(
    db: &mut Connection,
    agents: &AgentCaps,
    serving: &Arc<Serving>,
    home: &Path,
    pending: &ProjectPending,
) -> Result<(), String> {
    let done = land(db, home, pending);
    let there = landed(db, pending).map_err(|_| match done {
        Ok(()) => UNFINISHED,
        Err(_) => crate::session::STORE_FAILED,
    })?;
    if !there {
        clear(db, pending)?;
        return Err(done.err().unwrap_or_else(|| "projects_move_failed".into()));
    }
    settle(db, agents, serving)?;
    Ok(())
}

/// Tells open pages that a project is somewhere else, or that a move of one ended.
fn tell(db: &mut Connection, switches: &HostSwitches, serving: &Arc<Serving>) {
    let changed = ProjectsChanged { changed: true };
    let told = workflow_host::write_as(
        "projects",
        db,
        switches,
        serving,
        &projects::RENAME,
        |host| projects::emit_projects_changed(host, &changed),
    );
    if let Err(refusal) = told {
        eprintln!("projects_move_not_told {refusal:?}");
    }
}

fn keep_end(db: &Connection, project: &str, code: Option<&str>) {
    let end = MoveEnd {
        project: project.to_owned(),
        code: code.map(str::to_owned),
        at_ms: super::now_ms(),
    };
    if landing::keep_end(db, &end).is_err() {
        eprintln!("projects_move_end_not_kept");
    }
}

/// Holds the mark that a copy is running until it is dropped, however the copy ends.
struct Running(Arc<AtomicBool>);

impl Running {
    fn new(copying: &Arc<AtomicBool>) -> Self {
        copying.store(true, Ordering::SeqCst);
        Self(Arc::clone(copying))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Whether two folders are on one disk, so a move between them is a rename.
fn same_disk(one: &Path, other: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!(
        (std::fs::metadata(one), std::fs::metadata(other)),
        (Ok(one), Ok(other)) if one.dev() == other.dev()
    )
}

/// The first bytes of a small git link file, none when it is no plain file.
fn link_text(file: &Path) -> Option<String> {
    let found = std::fs::symlink_metadata(file).ok()?;
    let small = found.is_file() && found.len() <= 64 * 1024;
    small.then(|| std::fs::read_to_string(file).ok())?
}

/// A path with every `.` and `..` taken out by its text alone.
fn plain(path: &Path) -> PathBuf {
    path.components().fold(PathBuf::new(), |mut at, part| {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                at.pop();
            }
            part => at.push(part),
        }
        at
    })
}

/// The worktrees the owner linked to a project that are outside its folder. A link is a whole
/// path, or one from the folder of its note.
fn outside_worktrees(origin: &Path) -> usize {
    let Ok(notes) = std::fs::read_dir(origin.join(".git/worktrees")) else {
        return 0;
    };
    notes
        .flatten()
        .filter_map(|note| {
            let link = link_text(&note.path().join("gitdir"))?;
            Some(plain(&note.path().join(link.trim_end())))
        })
        .filter(|path| !path.starts_with(origin))
        .count()
}

/// Whose git data a checkout with a git link in place of a git folder uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shares {
    Nobody,
    Repository,
    Submodule,
    Elsewhere,
}

fn shares(origin: &Path) -> Shares {
    let Some(text) = link_text(&origin.join(".git")) else {
        return Shares::Nobody;
    };
    let link = Path::new(text.trim_end().trim_start_matches("gitdir:").trim());
    let named = |name: &str| link.components().any(|part| part.as_os_str() == name);
    if link.parent().and_then(Path::file_name) == Some("worktrees".as_ref()) {
        Shares::Repository
    } else if named("modules") {
        Shares::Submodule
    } else {
        Shares::Elsewhere
    }
}

/// A move that may run now.
struct Planned {
    home: PathBuf,
    origin: PathBuf,
    target: PathBuf,
}

impl Dispatch {
    /// The move of a project that may run now, or why none may. A move left on record is
    /// settled first, so one that was not finished gets another try.
    fn planned_move(&self, db: &mut Connection, project: &str) -> Result<Planned, &'static str> {
        let agents = self.agents.as_ref().ok_or("projects_move_agents_unknown")?;
        let failed = |_| crate::session::STORE_FAILED;
        if self.copying.load(Ordering::SeqCst) {
            return Err("projects_move_busy");
        }
        if let Settled::Finished(finished) = settle(db, agents, &self.serving)? {
            keep_end(db, &finished, None);
            tell(db, &self.switches, &self.serving);
        }
        if home::pending(db).map_err(failed)?.is_some() {
            return Err("projects_move_home_moving");
        }
        let tx = db.transaction().map_err(|_| crate::session::STORE_FAILED)?;
        let log = HostLog::reading(&tx);
        let origin =
            crate::project_policy::project_folder(&StorageCaps::new(&log, 0), &tx, project)
                .map_err(|_| "projects_move_missing")?;
        let home = home::home(&tx)
            .map_err(failed)?
            .ok_or("projects_home_unset")?;
        let home = home.canonicalize().map_err(|_| "projects_home_missing")?;
        if origin.starts_with(&home) {
            return Err("projects_move_inside");
        }
        if home.starts_with(&origin) {
            return Err("projects_move_holds_home");
        }
        let name = origin
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| watch::plain_name(name))
            .ok_or("projects_move_missing")?;
        let target = home.join(name);
        if std::fs::symlink_metadata(&target).is_ok() {
            return Err("projects_move_exists");
        }
        if agents.holds(project) {
            return Err("projects_move_agents");
        }
        if agents.has_shell(project) {
            return Err("projects_move_terminals");
        }
        Ok(Planned {
            home,
            origin,
            target,
        })
    }

    /// What the owner is shown before a project moves. Input: the project id. Output:
    /// `{"source","target","can_move","can_copy","linked","submodule","worktrees"}`, or the
    /// refusal.
    pub(super) fn plan_project_move(&self, project: &str) -> Vec<u8> {
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        match self.planned_move(&mut db, project) {
            Ok(plan) => {
                let shares = shares(&plan.origin);
                json!({
                    "source": plan.origin,
                    "target": plan.target,
                    "can_move": same_disk(&plan.origin, &plan.home),
                    "can_copy": shares == Shares::Nobody,
                    "linked": shares == Shares::Repository,
                    "submodule": shares == Shares::Submodule,
                    "worktrees": outside_worktrees(&plan.origin),
                })
                .to_string()
                .into_bytes()
            }
            Err(code) => refused(code),
        }
    }

    /// Moves or copies a project once the owner confirmed both paths, checked again as they
    /// stand now. A large copy runs on a thread of its own. Input: the JSON list of project
    /// id, shown source, shown target and `move` or `copy`. Output: `{"done":true}`, with
    /// `"copying":true` while a copy still runs, or the refusal.
    pub(super) fn move_project(&self, value: &str) -> Vec<u8> {
        match self.start_move(value, COPY_WAIT) {
            Ok(copying) => {
                let mut done: Value = json!({ "done": true });
                if copying {
                    done["copying"] = Value::Bool(true);
                }
                done.to_string().into_bytes()
            }
            Err(code) => refused(&code),
        }
    }

    /// Carries out [`Self::move_project`]. A copy that outlasts `wait` goes on by itself, and
    /// how it ends is kept for the project's page. Output: whether one does.
    pub(super) fn start_move(&self, value: &str, wait: Duration) -> Result<bool, String> {
        let (project, source, target, way) =
            serde_json::from_str::<(String, PathBuf, PathBuf, String)>(value)
                .map_err(|_| "projects_move_missing")?;
        let mode = match way.as_str() {
            "move" => MoveMode::Move,
            "copy" => MoveMode::Copy,
            _ => return Err("projects_move_missing".into()),
        };
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let plan = self.planned_move(&mut db, &project)?;
        if plan.origin != source || plan.target != target {
            return Err("projects_move_changed".into());
        }
        if mode == MoveMode::Move && !same_disk(&plan.origin, &plan.home) {
            return Err("projects_move_cross_volume".into());
        }
        let agents = Arc::clone(self.agents.as_ref().ok_or("projects_move_agents_unknown")?);
        let installs = self.installs();
        let moving = installs.begin(Task::Moves).ok_or(HOST_STOPPING)?;
        landing::forget_end(&db).map_err(store_failed)?;
        if mode == MoveMode::Move {
            let pending = record(&mut db, &project, plan.origin, plan.target, mode)?;
            let moved = carry_out(&mut db, &agents, &self.serving, &plan.home, &pending);
            tell(&mut db, &self.switches, &self.serving);
            return moved.map(|()| false);
        }
        let mut own = crate::store::open(&self.state_root).map_err(|refusal| refusal.0)?;
        let pending = record(&mut db, &project, plan.origin, plan.target, mode)?;
        let running = Running::new(&self.copying);
        drop(db);
        let serving = Arc::clone(&self.serving);
        let switches = self.switches.clone();
        let (done, waiting) = mpsc::channel();
        drop(moving);
        let installs = self.installs();
        std::thread::spawn(move || {
            let Some(_copying) = installs.begin(Task::Copies) else {
                let _ = done.send(Err(HOST_STOPPING.to_owned()));
                return;
            };
            let copied = carry_out(&mut own, &agents, &serving, &plan.home, &pending);
            if let Err(code) = &copied {
                eprintln!("projects_copy_refused code={code}");
            }
            keep_end(
                &own,
                &pending.project,
                copied.as_ref().err().map(String::as_str),
            );
            drop(running);
            tell(&mut own, &switches, &serving);
            let _ = done.send(copied);
        });
        match waiting.recv_timeout(wait) {
            Ok(copied) => {
                let db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
                let _ = landing::forget_end(&db);
                copied.map(|()| false)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(true),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("projects_move_failed".into()),
        }
    }

    /// Ends a project move still on record, as a host start does, and keeps how for the
    /// project's page.
    pub(crate) fn settle_project_move(&self) {
        let Some(agents) = self.agents.as_ref() else {
            return;
        };
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        match settle(&mut db, agents, &self.serving) {
            Ok(Settled::Nothing) => {}
            Ok(Settled::Finished(project)) => keep_end(&db, &project, None),
            Ok(Settled::Stayed(project)) => {
                keep_end(&db, &project, Some("projects_move_stopped"));
            }
            Err(code) => eprintln!("projects_move_not_settled code={code}"),
        }
    }
}

#[cfg(test)]
#[path = "owner_move_tests.rs"]
mod tests;
