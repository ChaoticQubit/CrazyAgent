//! The owner's way out of a move whose folder cannot be seen: the folder the owner picks is
//! the project from then on. No folder is moved or deleted.

use super::{
    Dispatch, Settled, StorageCaps, Task, UNLINKED, hold, keep_end, keep_ends, settle, settle_all,
    step, store_failed, tell,
};
use super::{HOST_STOPPING, HostLog, Step};
use crate::daemon::requests::refused;
use crate::project_policy::project_name;
use kernel_storage::fs_home::add;
use kernel_storage::fs_home::home::{self, ProjectPending};
use kernel_storage::fs_home::landing::{self, FolderMark};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::PoisonError;

/// A folder that may be the project of a move on record that cannot be settled.
struct Found {
    pending: ProjectPending,
    name: String,
    home: PathBuf,
    folder: PathBuf,
    shown: Value,
}

/// Puts on record that a project is the folder the owner picked: its place by name, and the
/// move as one that ended in that folder, which settling then finishes, at the next start if
/// not before. Inputs: the store, the move on record, the project's folder name, the checked
/// folder and the projects folder. Output: the move as it is now on record.
pub(super) fn switch(
    db: &mut Connection,
    pending: &ProjectPending,
    name: &str,
    folder: &Path,
    home: &Path,
) -> Result<ProjectPending, &'static str> {
    let left = match pending.origin == folder {
        true => &pending.target,
        false => &pending.origin,
    };
    let ended = ProjectPending {
        origin: left.clone(),
        target: folder.to_path_buf(),
        mode: home::MoveMode::Move,
        ..pending.clone()
    };
    let mark = FolderMark::of(folder).ok_or("home_source_missing")?;
    let outside = (!folder.starts_with(home)).then_some(folder);
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| crate::session::STORE_FAILED)?;
    add::set_place(&tx, name, outside).map_err(store_failed)?;
    home::redirect_project_pending(&tx, &ended).map_err(store_failed)?;
    landing::record(&tx, ended.exchange, &mark).map_err(store_failed)?;
    tx.commit().map_err(|_| crate::session::STORE_FAILED)?;
    Ok(ended)
}

impl Dispatch {
    /// The folder the owner picked, checked as it stands now, with every move on record
    /// settled first, so a folder that is back needs no choice.
    fn found(
        &self,
        db: &mut Connection,
        running: Option<&str>,
        project: &str,
        picked: &str,
    ) -> Result<Found, String> {
        let agents = self.agents.as_ref().ok_or("projects_move_agents_unknown")?;
        if running.is_some() {
            return Err("projects_move_busy".into());
        }
        let ends = settle_all(db, agents, &self.serving)?;
        if keep_ends(db, ends.iter()) {
            tell(db, &self.switches, &self.serving);
        }
        let pending = match ends.into_iter().find(|(held, _)| held.project == project) {
            Some((pending, Ok(Settled::Away(_)))) => pending,
            Some((_, Err(code))) => return Err(code.into()),
            _ => return Err("projects_move_settled".into()),
        };
        let tx = db.transaction().map_err(|_| crate::session::STORE_FAILED)?;
        let log = HostLog::reading(&tx);
        let name = project_name(&StorageCaps::new(&log, 0), project)
            .map_err(|_| "projects_move_missing")?;
        let home = home::home(&tx)
            .map_err(store_failed)?
            .ok_or("projects_home_unset")?;
        let home = home.canonicalize().unwrap_or(home);
        let folder =
            add::check_found(&tx, (&home, &self.state_root), picked, &name).map_err(|no| no.0)?;
        let mark = FolderMark::of(&folder).ok_or("home_source_missing")?;
        let others: Vec<Value> = [&pending.origin, &pending.target]
            .into_iter()
            .filter(|path| **path != folder)
            .map(|path| json!({ "path": path, "there": path.symlink_metadata().is_ok() }))
            .collect();
        let shown = json!({
            "project": project,
            "folder": folder,
            "made": [mark.device, mark.inode],
            "others": others,
        });
        Ok(Found {
            pending,
            name,
            home,
            folder,
            shown,
        })
    }

    /// What the owner is shown before a picked folder becomes the project. Input: the JSON
    /// list of project id and picked path. Output: `{"project","folder","made","others"}`,
    /// each other place with whether anything is there, or the refusal.
    pub(in crate::daemon::dispatch) fn plan_project_folder(&self, value: &str) -> Vec<u8> {
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let running = hold(&self.copying);
        let found = serde_json::from_str::<(String, String)>(value)
            .map_err(|_| "projects_move_missing".to_owned())
            .and_then(|(project, picked)| {
                self.found(&mut db, running.as_deref(), &project, &picked)
            });
        match found {
            Ok(found) => found.shown.to_string().into_bytes(),
            Err(code) => refused(&code),
        }
    }

    /// Makes a folder the project once the owner confirmed what was shown, checked again as
    /// it stands now. Input: what [`Self::plan_project_folder`] answered. Output:
    /// `{"done":true}` or the refusal.
    pub(in crate::daemon::dispatch) fn use_project_folder(&self, value: &str) -> Vec<u8> {
        match self.use_folder(value) {
            Ok(()) => br#"{"done":true}"#.to_vec(),
            Err(code) => refused(&code),
        }
    }

    fn use_folder(&self, value: &str) -> Result<(), String> {
        let shown: Value = serde_json::from_str(value).map_err(|_| "projects_move_missing")?;
        let (Some(project), Some(picked)) = (shown["project"].as_str(), shown["folder"].as_str())
        else {
            return Err("projects_move_missing".into());
        };
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let running = hold(&self.copying);
        let found = self.found(&mut db, running.as_deref(), project, picked)?;
        if found.shown != shown {
            return Err("projects_move_changed".into());
        }
        let agents = self.agents.as_ref().ok_or("projects_move_agents_unknown")?;
        let installs = self.installs();
        let _moving = installs.begin(Task::Moves).ok_or(HOST_STOPPING)?;
        landing::forget_end(&db, project).map_err(store_failed)?;
        let Found {
            pending,
            name,
            home,
            folder,
            ..
        } = found;
        let mut left = false;
        if folder != pending.origin && folder != pending.target {
            let back = ProjectPending {
                origin: pending.target.clone(),
                target: pending.origin.clone(),
                ..pending.clone()
            };
            for next in [Step::Records, Step::Policy] {
                step(next, &mut db, agents, &self.serving, &back)?;
            }
            left = agents.relinked(project, &pending.target, &folder)?;
        }
        let ended = switch(&mut db, &pending, &name, &folder, &home)?;
        let done = settle(&mut db, agents, &self.serving, &ended);
        if let Ok(Settled::Finished { unlinked }) = done
            && (unlinked || left)
        {
            keep_end(&db, project, Some(UNLINKED));
        }
        tell(&mut db, &self.switches, &self.serving);
        match done? {
            Settled::Finished { .. } => Ok(()),
            Settled::Away(code) => Err(code.into()),
            Settled::Stayed => Err("projects_move_changed".into()),
        }
    }
}
