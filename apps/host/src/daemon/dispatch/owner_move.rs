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
use kernel_storage::fs_home::home::{self, MoveMode, ProjectPending};
use kernel_storage::fs_home::move_dir::{MoveRefusal, move_into};
use kernel_storage::fs_home::{add, watch};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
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

/// Whether the folder of a move on record is at its target: a copy takes its name only once
/// checked whole, and a moved folder is gone from where it was.
pub(super) fn landed(pending: &ProjectPending) -> bool {
    let folder = |path: &Path| std::fs::symlink_metadata(path).map(|found| found.is_dir());
    let arrived = matches!(folder(&pending.target), Ok(true));
    match pending.mode {
        MoveMode::Copy => arrived,
        MoveMode::Move => arrived && folder(&pending.origin).is_err(),
    }
}

/// Puts a move on record, before the disk changes.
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
    tx.commit().map_err(|_| crate::session::STORE_FAILED)?;
    Ok(pending)
}

/// Moves or copies the folder of a move on record to its target.
pub(super) fn land(home: &Path, pending: &ProjectPending) -> Result<(), String> {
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
        return add::copy_in(home, &source).map_err(|refusal| refusal.0);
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

/// Ends a move on record by what the disk shows: finished when the folder is at the target,
/// else forgotten, with the project still where it was.
pub(super) fn settle(
    db: &mut Connection,
    agents: &AgentCaps,
    serving: &Arc<Serving>,
) -> Result<(), &'static str> {
    let Some(pending) = home::project_pending(db).map_err(|_| crate::session::STORE_FAILED)? else {
        return Ok(());
    };
    if !landed(&pending) {
        return clear(db, &pending);
    }
    Step::ALL
        .iter()
        .try_for_each(|next| step(*next, db, agents, serving, &pending))
}

/// Carries out a move on record. A refusal leaves the project where it was and nothing on
/// record.
fn carry_out(
    db: &mut Connection,
    agents: &AgentCaps,
    serving: &Arc<Serving>,
    home: &Path,
    pending: &ProjectPending,
) -> Result<(), String> {
    if let Err(code) = land(home, pending)
        && (pending.mode == MoveMode::Copy || !landed(pending))
    {
        clear(db, pending)?;
        return Err(code);
    }
    Ok(settle(db, agents, serving)?)
}

/// Whether two folders are on one disk, so a move between them is a rename.
fn same_disk(one: &Path, other: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!(
        (std::fs::metadata(one), std::fs::metadata(other)),
        (Ok(one), Ok(other)) if one.dev() == other.dev()
    )
}

/// The worktrees the owner linked to a project that are outside its folder.
fn outside_worktrees(origin: &Path) -> usize {
    let Ok(notes) = std::fs::read_dir(origin.join(".git/worktrees")) else {
        return 0;
    };
    notes
        .flatten()
        .filter_map(|note| std::fs::read_to_string(note.path().join("gitdir")).ok())
        .filter(|path| !Path::new(path.trim_end()).starts_with(origin))
        .count()
}

/// A move that may run now.
struct Planned {
    home: PathBuf,
    origin: PathBuf,
    target: PathBuf,
}

impl Dispatch {
    /// The move of a project that may run now, or why none may.
    fn planned_move(&self, db: &mut Connection, project: &str) -> Result<Planned, &'static str> {
        let agents = self.agents.as_ref().ok_or("projects_move_agents_unknown")?;
        let failed = |_| crate::session::STORE_FAILED;
        if home::project_pending(db).map_err(failed)?.is_some() {
            return Err("projects_move_busy");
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
    /// `{"source","target","can_move","can_copy","worktrees"}`, or the refusal.
    pub(super) fn plan_project_move(&self, project: &str) -> Vec<u8> {
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        match self.planned_move(&mut db, project) {
            Ok(plan) => {
                let own_checkout = !std::fs::symlink_metadata(plan.origin.join(".git"))
                    .is_ok_and(|found| found.is_file());
                json!({
                    "source": plan.origin,
                    "target": plan.target,
                    "can_move": same_disk(&plan.origin, &plan.home),
                    "can_copy": own_checkout,
                    "linked": !own_checkout,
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
        match self.start_move(value) {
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

    fn start_move(&self, value: &str) -> Result<bool, String> {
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
        let pending = record(&mut db, &project, plan.origin, plan.target, mode)?;
        if mode == MoveMode::Move {
            carry_out(&mut db, &agents, &self.serving, &plan.home, &pending)?;
            return Ok(false);
        }
        drop(db);
        let mut own = crate::store::open(&self.state_root).map_err(|refusal| refusal.0)?;
        let serving = Arc::clone(&self.serving);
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
            let _ = done.send(copied);
        });
        match waiting.recv_timeout(COPY_WAIT) {
            Ok(copied) => copied.map(|()| false),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(true),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("projects_move_failed".into()),
        }
    }

    /// Ends a project move still on record, as a host start does.
    pub(crate) fn settle_project_move(&self) {
        let Some(agents) = self.agents.as_ref() else {
            return;
        };
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(code) = settle(&mut db, agents, &self.serving) {
            eprintln!("projects_move_unfinished code={code}");
        }
    }
}

#[cfg(test)]
#[path = "owner_move_tests.rs"]
mod tests;
