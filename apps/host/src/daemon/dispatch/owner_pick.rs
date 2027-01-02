use super::{Dispatch, Phase};
use crate::daemon::requests::{PICK_REFUSED, refused};
use crate::github_worker;
use crate::key_files::CopyFor;
use crate::sdk_folders;
use crate::sdk_fs::FsCaps;
use crate::sdk_install::{HOST_STOPPING, Task};
use crate::sdk_storage::StorageCaps;
use crate::serving::{self, Serving};
use bus_gateway::{Confirmed, Gateway, Switches};
use kernel_storage::fs_home::home::{self, PendingHome};
use kernel_storage::fs_home::pick::{PICKS, PickHeld, PickKind};
use kernel_storage::fs_home::{add, move_home, watch};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use sdk::Refusal;
use sdk::generated::envelope::call_wire;
use sdk_host::{Bound, Providers};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, mpsc};
use std::time::Duration;

/// The most bytes of a new folder's name.
const NAME_BYTES_MAX: usize = 255;

/// The longest a pick waits for a copy before it answers that the copy goes on.
const COPY_WAIT: Duration = Duration::from_secs(5);

/// The capability that moves the projects folder to a picked place.
const MOVE_HOME: &str = "projects.move_home";

/// The refusal while a terminal of any project is open.
#[cfg(unix)]
const TERMINALS_OPEN: &str = "home_move_terminals_open";

/// The capability that finishes or undoes a projects folder move that stopped part way.
const END_MOVE: &str = "projects.end_move";

/// What the owner picked, by the request that carries it: the first projects folder, a new
/// folder in it, a place to move it to, the end of a move that will not run, a folder to
/// copy in or to keep where it is, one the app keeps its own copy of, or the one that is the
/// project of a move whose folder cannot be seen.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Picking {
    SetHome,
    NewFolder,
    NewDemoFolder,
    MoveHome,
    DropMove,
    CopyIn,
    KeepPlace,
    PlanTrash,
    Trash,
    KeepFolder,
    PlanProjectMove,
    MoveProject,
    PlanProjectFolder,
    UseProjectFolder,
}

/// What a page keeps a copy of a folder for, the permission it must hold to and the rule for
/// what stays out of the copy.
const KEPT_FOR: [(&str, &str, CopyFor); 3] = [
    ("skill", "packs.write", CopyFor::Packs),
    ("hooks", "packs.write", CopyFor::Packs),
    ("notes", "memory.write", CopyFor::Notes),
];

/// The permission a kept folder needs, what it is copied for and its path, read from the pick's
/// `[purpose, path]`.
fn kept_for(value: &str) -> Option<(&'static str, CopyFor, String)> {
    let [purpose, path] = serde_json::from_str::<[String; 2]>(value).ok()?;
    let (_, needs, copied) = KEPT_FOR.iter().find(|(known, ..)| *known == purpose)?;
    Some((needs, *copied, path))
}

impl Picking {
    /// The permission the session's plugin must hold for this pick. Input: the pick's value.
    /// Output: it, none for a folder kept for nothing known.
    pub fn needs(self, value: &str) -> Option<&'static str> {
        Some(match self {
            Self::SetHome
            | Self::NewFolder
            | Self::NewDemoFolder
            | Self::CopyIn
            | Self::KeepPlace
            | Self::PlanProjectMove
            | Self::MoveProject
            | Self::PlanProjectFolder
            | Self::UseProjectFolder => "projects.write",
            Self::PlanTrash | Self::Trash => "projects.remove",
            Self::MoveHome | Self::DropMove => "projects.move",
            Self::KeepFolder => kept_for(value)?.0,
        })
    }

    /// The copy a pick made for notes, which only the page it was picked on uses. Inputs: the
    /// pick's value and its answer. Output: the copy's id, none for any other pick.
    pub fn notes_copy(self, value: &str, answer: &[u8]) -> Option<String> {
        if self != Self::KeepFolder || kept_for(value)?.1 != CopyFor::Notes {
            return None;
        }
        let answer: serde_json::Value = serde_json::from_slice(answer).ok()?;
        answer["folder"].as_str().map(str::to_owned)
    }
}

/// The pick of the planned home move, held until the move runs or is dropped.
pub(super) type Moving = PickHeld<'static>;

/// A picked folder by its real path, refused when it is no folder, a file system root, the
/// owner's home folder or above it, or holds or lies in the host's own data.
fn safe_folder(path: &str, state_root: &Path) -> Result<PathBuf, &'static str> {
    let given = Path::new(path);
    if !given.is_absolute() {
        return Err("projects_home_not_folder");
    }
    let real = given.canonicalize().map_err(|_| "projects_home_missing")?;
    if !real.is_dir() {
        return Err("projects_home_not_folder");
    }
    let owner = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .and_then(|owner| owner.canonicalize().ok());
    let data = state_root
        .canonicalize()
        .map_err(|_| "projects_home_unsafe")?;
    match sdk_folders::out_of_bounds(&real, owner.as_deref(), &data) {
        true => Err("projects_home_unsafe"),
        false => Ok(real),
    }
}

/// Whether a text names one new folder and nothing else.
fn folder_name(name: &str) -> bool {
    (1..=NAME_BYTES_MAX).contains(&name.len())
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|mark| mark.is_control() || matches!(mark, '/' | '\\' | ':'))
}

fn set_home(db: &mut Connection, state_root: &Path, path: &str) -> Result<(), &'static str> {
    let folder = safe_folder(path, state_root)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| crate::session::STORE_FAILED)?;
    if home::home(&tx)
        .map_err(|_| crate::session::STORE_FAILED)?
        .is_some()
    {
        return Err("projects_home_set");
    }
    home::set_home(&tx, &folder).map_err(|_| "projects_home_not_folder")?;
    tx.commit().map_err(|_| crate::session::STORE_FAILED)
}

/// Makes one new folder in the saved projects home. Output: its path.
fn new_folder(db: &Connection, name: &str) -> Result<PathBuf, &'static str> {
    let folder = folder_for(db, name)?;
    std::fs::create_dir(&folder).map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => "home_folder_exists",
        _ => "home_folder_failed",
    })?;
    Ok(folder)
}

/// Where a new folder of a name goes in the saved projects home, the name free of every
/// folder kept in another place. Output: its path.
fn folder_for(db: &Connection, name: &str) -> Result<PathBuf, &'static str> {
    if !folder_name(name) {
        return Err("home_folder_name");
    }
    let kept = add::places(db).map_err(|_| crate::session::STORE_FAILED)?;
    if kept.iter().any(|held| held.eq_ignore_ascii_case(name)) {
        return Err("home_folder_exists");
    }
    let saved = home::home(db)
        .map_err(|_| crate::session::STORE_FAILED)?
        .ok_or("projects_home_unset")?;
    Ok(saved.join(name))
}

/// Makes the demo project's folder in the projects folder, or finishes the one the app made
/// before. Refused while a home move has folders in two places and when another folder of that
/// name is already there.
fn new_demo_folder(db: &mut Connection, serving: &Arc<Serving>) -> Result<(), &'static str> {
    if move_home::unfinished(db).map_err(|_| crate::session::STORE_FAILED)? {
        return Err("home_move_in_progress");
    }
    let folder = folder_for(db, demo_seed::FOLDER)?;
    demo_seed::make(db, serving, &folder)
}

/// Ends a home move still on record, as a host start does, so a new one can be planned.
fn end_move(db: &Connection, state_root: &Path) -> Result<(), &'static str> {
    move_home::recover(db, state_root).map_err(|refusal| {
        eprintln!("home_move_recover_failed code={}", refusal.0);
        "home_move_in_progress"
    })
}

/// Refuses a move of the projects folder while a clone into it is queued or running.
fn no_clone(tx: &Transaction<'_>, switches: &dyn Switches) -> Result<(), &'static str> {
    match github_worker::clone_under_way(tx, switches) {
        Ok(false) => Ok(()),
        Ok(true) => Err("home_clone_running"),
        Err(_) => Err(crate::session::STORE_FAILED),
    }
}

/// Checks a home move and records it as pending. Output: the new home.
fn plan_move(
    db: &mut Connection,
    state_root: &Path,
    path: &str,
    exchange: u64,
    switches: &dyn Switches,
) -> Result<PathBuf, &'static str> {
    let failed = |_| crate::session::STORE_FAILED;
    let target = safe_folder(path, state_root)?;
    let origin = home::home(db)
        .map_err(failed)?
        .ok_or("projects_home_unset")?;
    if target == origin {
        return Err("home_move_same");
    }
    if target.starts_with(&origin) || origin.starts_with(&target) {
        return Err("home_move_nested");
    }
    if home::project_pending(db).map_err(failed)?.is_some() {
        return Err("move_project_in_progress");
    }
    let folders = watch::scan_all(&origin)
        .map_err(|_| "home_move_unreadable")?
        .ok_or("home_move_too_many")?;
    if folders
        .iter()
        .any(|name| target.join(name).symlink_metadata().is_ok())
    {
        return Err("home_destination_exists");
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| crate::session::STORE_FAILED)?;
    no_clone(&tx, switches)?;
    let pending = PendingHome {
        request: format!("pick-{exchange}"),
        exchange,
        origin,
        target: target.clone(),
        folders,
    };
    home::record_pending(&tx, &pending).map_err(failed)?;
    tx.commit().map_err(|_| crate::session::STORE_FAILED)?;
    Ok(target)
}

impl Dispatch {
    /// Gives a folder this host has just made its empty first commit. A failure leaves the
    /// folder plain, and the owner is asked for the commit as for any other folder.
    fn start_repository(&self, folder: &Path) {
        #[cfg(unix)]
        if let Some(agents) = &self.agents
            && let Err(refusal) = agents.start_repository(folder)
        {
            eprintln!("home_folder_commit_failed {refusal:?}");
        }
        #[cfg(not(unix))]
        let _ = folder;
    }

    /// Copies a picked folder into the projects folder on a thread of its own, so a large
    /// copy holds neither the store nor the request. Input: the picked path. Output:
    /// `{"done":true,"folder":".."}`, with `"copying":true` while it still runs, or the
    /// refusal.
    fn copy_in(&self, value: &str) -> Vec<u8> {
        let checked = {
            let db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
            home::home(&db)
                .map_err(|_| crate::session::STORE_FAILED.to_owned())
                .and_then(|saved| saved.ok_or_else(|| "projects_home_unset".to_owned()))
                .and_then(|saved| {
                    add::check(&saved, &self.state_root, value)
                        .and_then(|source| add::free(&db, &source).map(|()| source))
                        .map(|source| (saved, source))
                        .map_err(|refusal| refusal.0)
                })
        };
        let (saved, source) = match checked {
            Ok(checked) => checked,
            Err(code) => return refused(&code),
        };
        let folder = source.name.clone();
        let (done, waiting) = mpsc::channel();
        let installs = self.installs();
        std::thread::spawn(move || {
            let Some(_running) = installs.begin(Task::Copies) else {
                let _ = done.send(Err(HOST_STOPPING.to_owned()));
                return;
            };
            let copied = add::copy_in(&saved, &source).map_err(|refusal| refusal.0);
            if let Err(code) = &copied {
                eprintln!("home_copy_refused code={code}");
            }
            let _ = done.send(copied);
        });
        let copying = match waiting.recv_timeout(COPY_WAIT) {
            Ok(Ok(())) => false,
            Ok(Err(code)) => return refused(&code),
            Err(mpsc::RecvTimeoutError::Timeout) => true,
            Err(mpsc::RecvTimeoutError::Disconnected) => return refused("home_copy_failed"),
        };
        serde_json::json!({ "done": true, "folder": folder, "copying": copying })
            .to_string()
            .into_bytes()
    }

    /// Keeps a picked folder where it is. Input: the picked path. Output:
    /// `{"done":true,"folder":".."}`, or the refusal.
    fn keep_place(&self, value: &str) -> Vec<u8> {
        let db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = home::home(&db)
            .map_err(|_| crate::session::STORE_FAILED.to_owned())
            .and_then(|saved| saved.ok_or_else(|| "projects_home_unset".to_owned()))
            .and_then(|saved| {
                add::check(&saved, &self.state_root, value)
                    .and_then(|source| add::keep(&db, &source).map(|()| source.name))
                    .map_err(|refusal| refusal.0)
            });
        match kept {
            Ok(folder) => serde_json::json!({ "done": true, "folder": folder })
                .to_string()
                .into_bytes(),
            Err(code) => refused(&code),
        }
    }

    /// Keeps the app's own copy of a picked folder, then clears copies nothing names. Input:
    /// what it is for and the picked path. Output:
    /// `{"done":true,"folder":"<id>","left_out":[..],"left_out_count":n}`, the first paths that
    /// are not in the copy, those named like a key ahead of hidden ones, and how many there are,
    /// or the refusal.
    fn keep_folder(&self, value: &str) -> Vec<u8> {
        let Some((_, copied, picked)) = kept_for(value) else {
            return refused(PICK_REFUSED);
        };
        let kept = safe_folder(&picked, &self.state_root)
            .map_err(|code| match code {
                "projects_home_unsafe" => "folders_unsafe",
                _ => "folders_not_folder",
            })
            .and_then(|folder| sdk_folders::keep(&self.state_root, &folder, copied));
        self.sweep_folders();
        match kept {
            Ok(mut kept) => {
                let hidden =
                    |path: &String| path.rsplit('/').next().unwrap_or(path).starts_with('.');
                kept.left_out.sort_by_key(hidden);
                serde_json::json!({
                    "done": true,
                    "folder": kept.id,
                    "left_out": kept.left_out.iter().take(sdk_folders::LEFT_OUT_NAMED).collect::<Vec<_>>(),
                    "left_out_count": kept.left_out.len(),
                })
                .to_string()
                .into_bytes()
            }
            Err(code) => {
                eprintln!("folders_keep_refused code={code}");
                refused(code)
            }
        }
    }

    /// Throws away picked copies no page shows any more, except one a skill or hook uses.
    /// Input: their ids.
    pub fn drop_copies(&self, copies: &[String]) {
        if copies.is_empty() {
            return;
        }
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let Ok(tx) = db.transaction() else {
            return;
        };
        let log = serving::writing(&tx, &self.serving);
        let storage = StorageCaps::new(&log, super::now_ms());
        for copy in copies {
            if sdk_folders::drop_unused(&self.state_root, &storage, copy).is_err() {
                eprintln!("folders_drop_refused");
            }
        }
    }

    /// Serves one owner pick. Inputs: what was picked and its path or name, empty for a drop.
    /// Output: `{"done":true}`, `{"pick":"<id>"}` for a planned move, or `{"refused":".."}`.
    pub fn pick(&self, picking: Picking, value: &str) -> Vec<u8> {
        if picking == Picking::CopyIn {
            return self.copy_in(value);
        }
        if picking == Picking::KeepPlace {
            return self.keep_place(value);
        }
        if picking == Picking::KeepFolder {
            return self.keep_folder(value);
        }
        if picking == Picking::PlanTrash {
            return self.plan_trash(value);
        }
        if picking == Picking::Trash {
            return self.trash(value);
        }
        #[cfg(unix)]
        if picking == Picking::PlanProjectMove {
            return self.plan_project_move(value);
        }
        #[cfg(unix)]
        if picking == Picking::MoveProject {
            return self.move_project(value);
        }
        #[cfg(unix)]
        if picking == Picking::PlanProjectFolder {
            return self.plan_project_folder(value);
        }
        #[cfg(unix)]
        if picking == Picking::UseProjectFolder {
            return self.use_project_folder(value);
        }
        if picking == Picking::MoveHome
            && let Err(code) = self.home_closed()
        {
            return refused(code);
        }
        let mut db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let mut moving = self.moving.lock().unwrap_or_else(PoisonError::into_inner);
        let done = match picking {
            Picking::CopyIn
            | Picking::KeepPlace
            | Picking::KeepFolder
            | Picking::PlanTrash
            | Picking::Trash => {
                unreachable!("answered above")
            }
            Picking::PlanProjectMove
            | Picking::MoveProject
            | Picking::PlanProjectFolder
            | Picking::UseProjectFolder => Err("projects_move_failed"),
            Picking::SetHome => set_home(&mut db, &self.state_root, value).map(|()| None),
            Picking::NewFolder => new_folder(&db, value).map(|folder| {
                self.start_repository(&folder);
                None
            }),
            Picking::NewDemoFolder => new_demo_folder(&mut db, &self.serving).map(|()| None),
            Picking::DropMove => {
                *moving = None;
                move_home::drop_unstarted(&db, &self.state_root)
                    .map(|()| None)
                    .map_err(|_| crate::session::STORE_FAILED)
            }
            Picking::MoveHome => {
                *moving = None;
                let exchange = super::now_ms();
                end_move(&db, &self.state_root)
                    .and_then(|()| {
                        plan_move(&mut db, &self.state_root, value, exchange, &self.switches)
                    })
                    .and_then(|target| {
                        PICKS
                            .mint("projects", PickKind::HomeTarget, exchange, target)
                            .map_err(|refusal| refusal.code())
                    })
                    .map(|pick| {
                        let id = pick.id();
                        *moving = Some(pick);
                        Some(id)
                    })
            }
        };
        match done {
            Ok(None) => br#"{"done":true}"#.to_vec(),
            Ok(Some(id)) => format!(r#"{{"pick":"{id}"}}"#).into_bytes(),
            Err(code) => refused(code),
        }
    }

    /// Runs the confirmed home move, or its end, on the store's connection with no transaction open, since
    /// the move settles in transactions of its own around the disk work. Inputs: as
    /// [`Dispatch::call`]. Output: the reply.
    pub(super) fn move_home(
        &self,
        plugin: &'static str,
        capability: &str,
        input: &[u8],
        confirmed: Option<Confirmed>,
    ) -> Vec<u8> {
        #[cfg(unix)]
        let _closed = confirmed.is_some().then(|| self.editor.keep_closed(None));
        #[cfg(unix)]
        if confirmed.is_some()
            && let Err(code) = self.home_left(capability)
        {
            let code = code.to_owned();
            return super::reply(Err::<Vec<u8>, _>(Refusal::Rejected { code }), true);
        }
        let db = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        let still = (capability == MOVE_HOME).then(|| self.agents_closed());
        let cloning = (capability == MOVE_HOME)
            .then(|| {
                let tx = db
                    .unchecked_transaction()
                    .map_err(|_| crate::session::STORE_FAILED)?;
                no_clone(&tx, &self.switches)
            })
            .and_then(Result::err);
        if let Some(code) = still
            .as_ref()
            .and_then(|still| still.as_ref().err())
            .copied()
            .or(cloning)
        {
            let code = code.to_owned();
            return super::reply(Err::<Vec<u8>, _>(Refusal::Rejected { code }), true);
        }
        let fs = FsCaps::new(&db, None, &super::TICKETS).with_home_move(&PICKS, &self.state_root);
        let providers = Providers {
            fs: &fs,
            ..Providers::NONE
        };
        let served = super::served();
        let mut gateway = Gateway::new(self.grants, super::host_refusals(), &self.switches);
        if let Some(confirmed) = confirmed {
            gateway = gateway.confirming(confirmed);
        }
        let host = Bound::serving(gateway.bind(plugin), &providers, &served);
        let result: Result<Vec<u8>, Refusal> = call_wire(&host, capability, input);
        let mut moving = self.moving.lock().unwrap_or_else(PoisonError::into_inner);
        if result.is_ok() {
            *moving = None;
        }
        super::reply(result, true)
    }

    /// Stops every editor for a move of the projects folder, or the end of one that stopped part
    /// way, once nothing else holds it back. Input: which of the two.
    ///
    /// # Errors
    ///
    /// As [`Self::agents_closed`], or `projects_editor_unended`.
    #[cfg(unix)]
    fn home_left(&self, capability: &str) -> Result<(), &'static str> {
        match capability == MOVE_HOME {
            true => self.home_closed()?,
            false => self.terminals_closed(None, TERMINALS_OPEN)?,
        }
        self.editor_left(None)?;
        self.terminals_closed(None, TERMINALS_OPEN)
    }

    /// [`Self::agents_closed`], once what the closed terminals left running was ended. The store must
    /// not be held.
    #[cfg(unix)]
    fn home_closed(&self) -> Result<(), &'static str> {
        self.terminals_closed(None, TERMINALS_OPEN)?;
        self.agents_closed().map(drop)
    }

    /// Keeps the agents still for a move of the projects folder, which would leave an open
    /// agent's folder or terminal behind. Output: the hold, `home_move_agents_open`,
    /// `home_move_terminals_open`, `projects_terminals_unended`, or `home_move_agents_unknown`
    /// when the agents cannot be asked.
    #[cfg(unix)]
    fn agents_closed(&self) -> Result<impl Sized + '_, &'static str> {
        let agents = self.agents.as_deref().ok_or("home_move_agents_unknown")?;
        self.terminals_known_closed(None, TERMINALS_OPEN)?;
        agents.all_closed().ok_or("home_move_agents_open")
    }

    /// No agent runs on this system, so none holds a move back.
    #[cfg(not(unix))]
    fn home_closed(&self) -> Result<(), &'static str> {
        Ok(())
    }

    /// As [`Self::home_closed`].
    #[cfg(not(unix))]
    fn agents_closed(&self) -> Result<(), &'static str> {
        Ok(())
    }

    /// Whether a call is the home move or its end, which [`Dispatch::move_home`] runs.
    pub(super) fn moves_home(phase: Phase, capability: &str) -> bool {
        phase == Phase::Act && [MOVE_HOME, END_MOVE].contains(&capability)
    }
}

#[path = "demo_seed.rs"]
mod demo_seed;

#[cfg(all(test, unix))]
#[path = "owner_pick_tests.rs"]
mod tests;
