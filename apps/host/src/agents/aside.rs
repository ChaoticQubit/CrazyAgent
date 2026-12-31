//! Folders an agent could write to, on their way out: each is moved aside whole in one step, so
//! what is left at its place is all of it or nothing, and is deleted on a thread of its own.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use notes::Notes;

use super::activity::{self, Told};
use super::finished::PREFIX;
use super::records::Record;
use super::{AgentCaps, discarded_git, now_ms};
use crate::layout::{move_folder, open_up, remove_folder};

/// What the host set aside, on disk, so that a start deletes nothing else.
mod notes;

/// The refusal of a folder that is no real folder at its own path.
pub(super) const UNSAFE: &str = "agents_project_folder_unsafe";
/// The refusal of a folder that stays, whole or in part.
pub(super) const UNREMOVED: &str = "agents_copy_remove_failed";
/// The refusal of a folder that stays whole since a disk is mounted in it.
pub(super) const HOLDS_DISK: &str = "agents_copy_holds_disk";

/// What stands between an agent's name and the time in the name something of it is set aside
/// under.
const REMOVED: &str = "-removed-";

/// Whether a name has the form of one that something of an agent is set aside under. The owner may
/// give a folder such a name too, so nothing is deleted for its name alone.
pub(super) fn is_aside(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    name.rsplit_once(REMOVED).is_some_and(|(agent, time)| {
        agent.starts_with(PREFIX)
            && !time.is_empty()
            && time.bytes().all(|byte| byte.is_ascii_digit())
    })
}

/// Whether a folder is there, as a real folder at exactly its path. One an agent let nobody look
/// at is opened up first. Output: the answer, or why it must not be touched.
fn is_real(folder: &Path) -> Result<bool, &'static str> {
    let look = || fs::symlink_metadata(folder);
    let found = look().or_else(|error| match error.kind() {
        ErrorKind::PermissionDenied => open_up(folder).and_then(|()| look()),
        _ => Err(error),
    });
    let found = match found {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        found => found.map_err(|_| UNREMOVED)?,
    };
    let real = kernel_sandbox::paths::canonical(folder).map_err(|_| UNSAFE)?;
    match found.is_dir() && real == folder {
        true => Ok(true),
        false => Err(UNSAFE),
    }
}

/// Removes a folder that is a real folder at exactly its path, with what was shut or locked in
/// it; an absent one is done.
pub(super) fn remove_real_folder(folder: &Path) -> Result<(), &'static str> {
    match is_real(folder)? {
        true => {
            super::land::steps::did("remove folder");
            remove_folder(folder).map_err(|_| UNREMOVED)
        }
        false => Ok(()),
    }
}

/// A folder to delete, and whose it was where the owner is to be told what of it stays.
struct Set {
    folder: PathBuf,
    owner: Option<Record>,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Set>,
    /// The folder being deleted.
    now: Option<PathBuf>,
    running: Option<std::thread::JoinHandle<()>>,
}

/// What the thread that deletes shares with the host.
struct Shared {
    queue: Mutex<Queue>,
    notes: Notes,
    state: PathBuf,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn remove(&self, folder: &Path) -> Result<(), &'static str> {
        remove_real_folder(folder)?;
        self.notes.drop(folder);
        Ok(())
    }

    /// Deletes the next folder, unless another one has its place by now. Output: false once none
    /// waits, with the thread's place given up.
    fn deleted_next(&self) -> bool {
        let mut held = self.queue();
        let Some(Set { folder, owner }) = held.waiting.pop_front() else {
            held.now = None;
            held.running = None;
            return false;
        };
        held.now = Some(folder.clone());
        drop(held);
        if !self.notes.has(&folder) {
            self.notes.drop(&folder);
            return true;
        }
        if let Err(code) = self.remove(&folder) {
            eprintln!(
                "agents_copy_removal_left code={code} folder={}",
                folder.display()
            );
            if let Some(record) = owner {
                let place = folder.strip_prefix(&record.root).unwrap_or(&folder);
                activity::tell(&self.state, &record, Told::PartLeft(place), now_ms());
            }
        }
        true
    }
}

/// The folders set aside that are being deleted, one after the other on one thread, so that no
/// caller waits for a large one. One that a stopped host left is deleted at the next start.
pub(super) struct Leaving(Arc<Shared>);

impl Leaving {
    /// Inputs: the host's state folder and the folder of the agents' records in it.
    pub(super) fn new(state: &Path, records: &Path) -> Self {
        Self(Arc::new(Shared {
            queue: Mutex::default(),
            notes: Notes::read(records),
            state: state.to_owned(),
        }))
    }

    /// Moves a folder out of its place, whole and in one step, and notes it as one to delete.
    /// Inputs: the folder, the one it goes to, on the same disk, which no confined agent can
    /// write, and the agent it was made for. Output: where it is now, none when there was none,
    /// or why it is still at its place, whole. One set aside already stays there.
    pub(super) fn set_aside(
        &self,
        folder: &Path,
        into: &Path,
        agent: &str,
    ) -> Result<Option<PathBuf>, &'static str> {
        if !is_real(folder)? {
            return Ok(None);
        }
        if self.0.notes.has(folder) {
            return Ok(Some(folder.to_owned()));
        }
        let named = |time| format!("{agent}{REMOVED}{time}");
        let name = self.0.notes.add(folder, named).map_err(|_| UNREMOVED)?;
        let aside = into.join(&name);
        super::land::steps::did("move folder");
        move_folder(folder, &aside).map_err(|error| {
            self.0.notes.drop(&aside);
            match error.kind() {
                ErrorKind::ResourceBusy => HOLDS_DISK,
                _ => UNREMOVED,
            }
        })?;
        Ok(Some(aside))
    }

    /// Sets the folder that a project's git has for a worktree aside beside the copies, out of
    /// the sight of git, and removes it at once where it cannot be moved. Inputs: the project, the
    /// folder and the agent. Output: where it is now, none when it is gone, or why some of it is
    /// at its place.
    pub(super) fn set_admin_aside(
        &self,
        root: &Path,
        admin: &Path,
        agent: &str,
    ) -> Result<Option<PathBuf>, &'static str> {
        let [copies, _] = places(root);
        self.set_aside(admin, &copies, agent)
            .or_else(|_| remove_real_folder(admin).map(|()| None))
    }

    /// Deletes a folder now, and the note of one that was set aside. Input: the folder. Output:
    /// done, or why some of it stays, noted as before.
    pub(super) fn remove(&self, folder: &Path) -> Result<(), &'static str> {
        self.0.remove(folder)
    }

    /// Has a folder that is set aside deleted. Inputs: the folder and the record of the agent it
    /// was made for, whose activity then says what stays, or none.
    pub(super) fn add(&self, folder: PathBuf, owner: Option<&Record>) {
        assert!(
            self.0.notes.number(&folder).is_some(),
            "only what the host set aside is deleted here"
        );
        let mut held = self.0.queue();
        held.waiting.push_back(Set {
            folder,
            owner: owner.cloned(),
        });
        if held.running.is_some() {
            return;
        }
        let shared = Arc::clone(&self.0);
        held.running = std::thread::Builder::new()
            .name("agent-copy-removal".to_owned())
            .spawn(move || while shared.deleted_next() {})
            .inspect_err(|error| eprintln!("agents_copy_removal_unstarted {error}"))
            .ok();
    }

    /// Whether a folder is being deleted or waits for it.
    pub(super) fn holds(&self, folder: &Path) -> bool {
        let held = self.0.queue();
        let waits = held.waiting.iter().any(|set| set.folder == folder);
        waits || held.now.as_deref() == Some(folder)
    }

    /// Waits until everything given so far is deleted or refused.
    #[cfg(test)]
    pub(super) fn wait(&self) {
        let running = self.0.queue().running.take();
        if let Some(running) = running {
            running.join().expect("the removal's thread");
        }
    }
}

/// The folders of a project that hold what is set aside.
pub(super) fn places(root: &Path) -> [PathBuf; 2] {
    let copies = root.join(kernel_common::names::CRAZYAGENT_DIRECTORY);
    [copies.join("worktrees"), root.join(discarded_git::FOLDER)]
}

impl AgentCaps {
    /// Deletes what the host set aside in the projects before it last stopped, or could not delete
    /// then. A folder it has no note of stays. A note whose folder is in no project is dropped once
    /// every project's folder is there to look in.
    pub(super) fn leave_again(&self) {
        let projects = self.projects.all();
        let roots = projects.iter().flatten().map(|id| self.projects.root(id));
        let roots: Vec<Option<PathBuf>> = roots.collect();
        let mut found = Vec::new();
        for place in roots.iter().flatten().flat_map(|root| places(root)) {
            let entries = fs::read_dir(place).into_iter().flatten().flatten();
            let ours = entries.map(|entry| entry.path());
            found.extend(ours.filter(|folder| self.leaving.0.notes.has(folder)));
        }
        let there = |root: &Option<PathBuf>| root.as_ref().is_some_and(|root| root.is_dir());
        if projects.is_some() && roots.iter().all(there) {
            self.leaving.0.notes.keep(&found);
        }
        for folder in found {
            self.leaving.add(folder, None);
        }
    }

    /// Has a git folder an agent no longer works with deleted, out of its admin folder first.
    /// Inputs: the record and the folder, which stays where it is when it cannot be moved.
    pub(super) fn put_away(&self, record: &Record, folder: &Path) {
        let [copies, _] = places(&record.root);
        match self.leaving.set_aside(folder, &copies, &record.id) {
            Ok(None) => {}
            Ok(Some(aside)) => self.leaving.add(aside, Some(record)),
            Err(code) => eprintln!("agents_git_folder_left code={code} id={}", record.id),
        }
    }

    /// Sets an agent's worktree and its admin folder aside, each whole, to be deleted meanwhile.
    /// Input: the record. Output: done, or why the worktree or the admin folder is where it was.
    pub(super) fn set_copy_aside(&self, record: &Record) -> Result<(), &'static str> {
        let lease = Self::lease(record);
        let [copies, _] = places(&record.root);
        let copy = self.leaving.set_aside(&lease.path, &copies, &record.id)?;
        if let Some(aside) = copy {
            self.leaving.add(aside, Some(record));
        }
        super::land::steps::at("copy removed");
        let admin = &lease.gitdir;
        let admin = self
            .leaving
            .set_admin_aside(&record.root, admin, &record.id)?;
        if let Some(aside) = admin {
            self.leaving.add(aside, Some(record));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
