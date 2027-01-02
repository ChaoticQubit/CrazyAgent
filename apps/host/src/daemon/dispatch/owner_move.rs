//! Moving or copying a project kept elsewhere into the projects folder. The move is on
//! record before the disk changes and until everything that named the old folder names the
//! new one, so a host that ends part way finishes it at its next start. Nothing here deletes
//! a file of the owner's.

use super::Dispatch;
use crate::agents::AgentCaps;
use crate::daemon::requests::refused;
use crate::project_policy::{UNLINKED, unseen_code};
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
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The longest a request waits for a copy before it answers that the copy goes on.
const COPY_WAIT: Duration = Duration::from_secs(5);

/// The refusal while a terminal of the project is open.
const TERMINALS_OPEN: &str = "projects_move_terminals";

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

/// How a move on record was settled: its folder had landed and it is finished, `unlinked` when
/// a git link of an agent's copy could not be changed, the folder had not and the project
/// stays where it was, or the folder cannot be seen and the move stays on record for the code
/// given.
#[derive(Debug, PartialEq, Eq)]
enum Settled {
    Finished { unlinked: bool },
    Stayed,
    Away(&'static str),
}

/// Each move on record with how settling it went.
type Ends = Vec<(ProjectPending, Result<Settled, &'static str>)>;

/// Puts a move on record, before the disk changes. A folder that will be renamed is on record
/// with it; for a copy it is the projects folder, and the copy's own folder once it is made.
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
    } else {
        let home = pending.target.parent().and_then(FolderMark::of);
        let home = home.ok_or("projects_home_missing")?;
        landing::record_home(&tx, exchange, &home).map_err(store_failed)?;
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

/// Runs one finishing step of a landed move. Output: whether it left a git link of an agent's
/// copy that names the old folder.
pub(super) fn step(
    step: Step,
    db: &mut Connection,
    agents: &AgentCaps,
    serving: &Arc<Serving>,
    pending: &ProjectPending,
) -> Result<bool, &'static str> {
    let ProjectPending {
        project,
        origin,
        target,
        exchange,
        ..
    } = pending;
    match step {
        Step::Records => agents.repoint(project, origin, target).map(|()| false),
        Step::Links => agents.relinked(project, origin, target),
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
            tx.commit().map_err(|_| crate::session::STORE_FAILED)?;
            Ok(false)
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

/// Puts the target on record as the folder of a rename that has none, when it can only be the
/// folder that was renamed: the origin is gone, and the target is a real folder on the disk of
/// the origin's parent, made no later than the move was recorded, when nothing had the target's
/// name. Inputs: the store and the move. Output: Ok, with or without a folder put on record.
fn mark_renamed(db: &Connection, pending: &ProjectPending) -> Result<(), &'static str> {
    let unmarked = pending.mode == MoveMode::Move
        && landing::recorded(db, pending.exchange)
            .map_err(store_failed)?
            .is_none();
    let gone = std::fs::symlink_metadata(&pending.origin)
        .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
    if !unmarked || !gone {
        return Ok(());
    }
    let beside = pending.origin.parent().and_then(FolderMark::of);
    let (Some(beside), Some(there)) = (beside, FolderMark::of(&pending.target)) else {
        return Ok(());
    };
    let recorded_ns = pending.exchange.saturating_mul(1_000_000);
    if beside.device != there.device || there.made_ns.is_none_or(|made| made > recorded_ns) {
        return Ok(());
    }
    landing::record(db, pending.exchange, &there).map_err(store_failed)
}

/// Ends one move on record by what the disk shows: finished when its own folder is at the
/// target, kept while its disk is away or that folder is at neither place, else forgotten with
/// what a stopped copy left, and the project still where it was. Its copy must not be running. A step that fails
/// leaves the move on record for another try.
fn settle(
    db: &mut Connection,
    agents: &AgentCaps,
    serving: &Arc<Serving>,
    pending: &ProjectPending,
) -> Result<Settled, &'static str> {
    mark_renamed(db, pending)?;
    if !landed(db, pending).map_err(store_failed)? {
        if landing::unseen(db, pending).map_err(store_failed)? {
            return Ok(Settled::Away(unseen_code(pending)));
        }
        let made = landing::recorded(db, pending.exchange).map_err(store_failed)?;
        if let (Some(home), Some(made)) = (pending.target.parent(), made) {
            add::sweep_move(home, pending.exchange, &made);
        }
        clear(db, pending)?;
        return Ok(Settled::Stayed);
    }
    let mut unlinked = false;
    for next in Step::ALL {
        unlinked |= step(next, db, agents, serving, pending).map_err(|code| {
            eprintln!("projects_move_step_failed step={next:?} code={code}");
            UNFINISHED
        })?;
    }
    Ok(Settled::Finished { unlinked })
}

/// Settles every move on record. No copy may be running.
fn settle_all(
    db: &mut Connection,
    agents: &AgentCaps,
    serving: &Arc<Serving>,
) -> Result<Ends, &'static str> {
    let pendings = home::project_pendings(db).map_err(store_failed)?;
    Ok(pendings
        .into_iter()
        .map(|pending| {
            let end = settle(db, agents, serving, &pending);
            (pending, end)
        })
        .collect())
}

/// Keeps for its project's page how a settled move ended. Output: whether any did.
fn keep_ends<'e>(
    db: &Connection,
    ends: impl Iterator<Item = &'e (ProjectPending, Result<Settled, &'static str>)>,
) -> bool {
    let mut any = false;
    for (pending, end) in ends {
        let code = match end {
            Ok(Settled::Finished { unlinked }) => unlinked.then_some(UNLINKED),
            Ok(Settled::Stayed) => Some("projects_move_stopped"),
            Ok(Settled::Away(_)) | Err(_) => continue,
        };
        keep_end(db, &pending.project, code);
        any = true;
    }
    any
}

/// Carries out a move on record. A refusal leaves the project where it was and nothing on
/// record, but for [`UNFINISHED`], when the folder landed and a finishing step failed. Output:
/// whether a git link of an agent's copy could not be changed.
fn carry_out(
    db: &mut Connection,
    agents: &AgentCaps,
    serving: &Arc<Serving>,
    home: &Path,
    pending: &ProjectPending,
) -> Result<bool, String> {
    let done = land(db, home, pending);
    let there = landed(db, pending).map_err(|_| match done {
        Ok(()) => UNFINISHED,
        Err(_) => crate::session::STORE_FAILED,
    })?;
    if !there {
        if landing::unseen(db, pending).map_err(|_| UNFINISHED)? {
            return Err(unseen_code(pending).into());
        }
        clear(db, pending)?;
        return Err(done.err().unwrap_or_else(|| "projects_move_failed".into()));
    }
    let settled = settle(db, agents, serving, pending)?;
    Ok(settled == Settled::Finished { unlinked: true })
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

/// The project whose folder is being copied, none when none is. Whoever holds the lock is
/// the only one to start or settle a move.
type Copying = Arc<Mutex<Option<String>>>;

fn hold(copying: &Copying) -> MutexGuard<'_, Option<String>> {
    copying.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Holds the mark that a copy is running until it is dropped, however the copy ends.
struct Running(Copying);

impl Drop for Running {
    fn drop(&mut self) {
        *hold(&self.0) = None;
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

/// Whose git data a checkout uses: its own, or, with a git link or a link to one or to a git
/// folder in place of its git folder, that of another place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shares {
    Nobody,
    Repository,
    Submodule,
    Elsewhere,
}

fn shares(origin: &Path) -> Shares {
    let git = origin.join(".git");
    let found = std::fs::symlink_metadata(&git);
    if !found.is_ok_and(|found| found.is_file() || found.is_symlink()) {
        return Shares::Nobody;
    }
    let real = git.canonicalize().ok();
    let Some(text) = real.and_then(|real| link_text(&real)) else {
        return Shares::Elsewhere;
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
    fn planned_move(
        &self,
        db: &mut Connection,
        running: Option<&str>,
        project: &str,
    ) -> Result<Planned, &'static str> {
        let agents = self.agents.as_ref().ok_or("projects_move_agents_unknown")?;
        let failed = |_| crate::session::STORE_FAILED;
        if running.is_some() {
            return Err("projects_move_busy");
        }
        let ends = settle_all(db, agents, &self.serving)?;
        let asked = |held: &ProjectPending| held.project == project;
        let told = ends
            .iter()
            .filter(|(held, end)| !asked(held) || matches!(end, Ok(Settled::Finished { .. })));
        if keep_ends(db, told) {
            tell(db, &self.switches, &self.serving);
        }
        match ends.iter().find(|(held, _)| asked(held)) {
            Some((_, Ok(Settled::Away(code)))) => return Err(code),
            Some((_, Err(code))) => return Err(code),
            _ => {}
        }
        if home::pending(db).map_err(failed)?.is_some() {
            return Err("projects_move_home_moving");
        }
        let tx = db.transaction().map_err(|_| crate::session::STORE_FAILED)?;
        let log = HostLog::reading(&tx);
        let storage = StorageCaps::new(&log, 0);
        let origin = crate::project_policy::project_folder(&storage, &tx, project)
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
        let name = crate::project_policy::project_name(&storage, project)
            .ok()
            .filter(|name| watch::plain_name(name))
            .ok_or("projects_move_missing")?;
        let target = home.join(name);
        if std::fs::symlink_metadata(&target).is_ok() {
            return Err("projects_move_exists");
        }
        if agents.holds(project) {
            return Err("projects_move_agents");
        }
        self.terminals_known_closed(Some(project), TERMINALS_OPEN)?;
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
        let _ = self.terminals_closed(Some(project), TERMINALS_OPEN);
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let running = hold(&self.copying);
        match self.planned_move(&mut db, running.as_deref(), project) {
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
    /// how it ends is kept for the project's page, as it is when a git link of an agent's copy
    /// could not be changed. Output: whether one does.
    pub(super) fn start_move(&self, value: &str, wait: Duration) -> Result<bool, String> {
        let (project, source, target, way) =
            serde_json::from_str::<(String, PathBuf, PathBuf, String)>(value)
                .map_err(|_| "projects_move_missing")?;
        let mode = match way.as_str() {
            "move" => MoveMode::Move,
            "copy" => MoveMode::Copy,
            _ => return Err("projects_move_missing".into()),
        };
        let planned = |db: &mut Connection, running: Option<&str>| {
            let plan = self.planned_move(db, running, &project)?;
            match plan.origin == source && plan.target == target {
                true => Ok(plan),
                false => Err("projects_move_changed"),
            }
        };
        let _closed = self.editor.keep_closed(Some(&project));
        let _ = self.terminals_closed(Some(&project), TERMINALS_OPEN);
        {
            let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
            planned(&mut db, hold(&self.copying).as_deref())?;
        }
        self.editor_left(Some(&project))?;
        let _ = self.terminals_closed(Some(&project), TERMINALS_OPEN);
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let mut running = hold(&self.copying);
        let plan = planned(&mut db, running.as_deref())?;
        if mode == MoveMode::Move && !same_disk(&plan.origin, &plan.home) {
            return Err("projects_move_cross_volume".into());
        }
        let agents = Arc::clone(self.agents.as_ref().ok_or("projects_move_agents_unknown")?);
        let installs = self.installs();
        let moving = installs.begin(Task::Moves).ok_or(HOST_STOPPING)?;
        landing::forget_end(&db, &project).map_err(store_failed)?;
        if mode == MoveMode::Move {
            let pending = record(&mut db, &project, plan.origin, plan.target, mode)?;
            let moved = carry_out(&mut db, &agents, &self.serving, &plan.home, &pending);
            if moved == Ok(true) {
                keep_end(&db, &project, Some(UNLINKED));
            }
            tell(&mut db, &self.switches, &self.serving);
            return moved.map(|_| false);
        }
        let mut own = crate::store::open(&self.state_root).map_err(|refusal| refusal.0)?;
        let pending = record(&mut db, &project, plan.origin, plan.target, mode)?;
        *running = Some(project.clone());
        drop(running);
        let running = Running(Arc::clone(&self.copying));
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
            let code = match &copied {
                Ok(unlinked) => unlinked.then_some(UNLINKED),
                Err(code) => {
                    eprintln!("projects_copy_refused code={code}");
                    Some(code.as_str())
                }
            };
            keep_end(&own, &pending.project, code);
            drop(running);
            tell(&mut own, &switches, &serving);
            let _ = done.send(copied);
        });
        match waiting.recv_timeout(wait) {
            Ok(copied) => {
                if copied != Ok(true) {
                    let db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
                    let _ = landing::forget_end(&db, &project);
                }
                copied.map(|_| false)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(true),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("projects_move_failed".into()),
        }
    }

    /// Ends the project moves still on record, as a host start does, and keeps how for each
    /// project's page.
    pub(crate) fn settle_project_move(&self) {
        let Some(agents) = self.agents.as_ref() else {
            return;
        };
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let running = hold(&self.copying);
        if running.is_some() {
            return;
        }
        match settle_all(&mut db, agents, &self.serving) {
            Ok(ends) => {
                keep_ends(&db, ends.iter());
            }
            Err(code) => eprintln!("projects_move_not_settled code={code}"),
        }
    }

    /// The work that settles a move left on record while the host runs, such as one whose disk
    /// came back, and tells open pages. It does nothing while a move or a copy runs.
    pub(crate) fn project_mover(
        &self,
    ) -> impl Fn() -> Result<(), StorageError> + Send + Sync + 'static {
        let copying = Arc::clone(&self.copying);
        let agents = self.agents.clone();
        let serving = Arc::clone(&self.serving);
        let switches = self.switches.clone();
        let state_root = self.state_root.clone();
        move || {
            let Some(agents) = agents.as_ref() else {
                return Ok(());
            };
            let running = hold(&copying);
            if running.is_some() {
                return Ok(());
            }
            let mut db = crate::store::open(&state_root)?;
            let failed = |code: &str| StorageError(code.to_owned());
            let ends = settle_all(&mut db, agents, &serving).map_err(failed)?;
            if keep_ends(&db, ends.iter()) {
                tell(&mut db, &switches, &serving);
            }
            Ok(())
        }
    }
}

#[path = "owner_found.rs"]
mod found;

#[cfg(test)]
#[path = "owner_move_tests.rs"]
mod tests;
