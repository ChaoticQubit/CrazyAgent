//! Folders an agent could write to, on their way out: each is moved aside whole in one step, so
//! what is left at its place is all of it or nothing, and is deleted on a thread of its own.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use late::Since;
use notes::Notes;
use rustix::io::Errno;

use super::activity::{self, Told};
use super::finished::PREFIX;
use super::records::Record;
use super::{AgentCaps, discarded_git, now_ms};
use crate::layout::{move_folder, open_up, remove_folder};

/// What was written into a folder after it was decided on.
pub(super) mod late;
/// What the host set aside, on disk, so that a start deletes nothing else.
mod notes;

/// The refusal of a folder that is no real folder at its own path.
pub(super) const UNSAFE: &str = "agents_project_folder_unsafe";
/// The refusal of a folder that stays, whole or in part.
pub(super) const UNREMOVED: &str = "agents_copy_remove_failed";
/// The refusal of a folder that stays whole since a disk is mounted in it.
pub(super) const HOLDS_DISK: &str = "agents_copy_holds_disk";

/// The refusal of a folder that stays whole since the host has too many files open.
const NO_FILE_FREE: &str = "agents_too_many_open_files";

/// The code of a failure to look at a folder or to move it: [`NO_FILE_FREE`] where that is why,
/// else the one given.
fn why(error: &std::io::Error, other: &'static str) -> &'static str {
    let short = [Errno::MFILE, Errno::NFILE].map(Errno::raw_os_error);
    match error
        .raw_os_error()
        .is_some_and(|code| short.contains(&code))
    {
        true => NO_FILE_FREE,
        false => other,
    }
}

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
pub(super) fn is_real(folder: &Path) -> Result<bool, &'static str> {
    let look = || fs::symlink_metadata(folder);
    let found = look().or_else(|error| match error.kind() {
        ErrorKind::PermissionDenied => open_up(folder).and_then(|()| look()),
        _ => Err(error),
    });
    let found = match found {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        found => found.map_err(|error| why(&error, UNREMOVED))?,
    };
    let real = kernel_sandbox::paths::canonical(folder).map_err(|error| why(&error, UNSAFE))?;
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

/// A folder to delete, whose it was, and whether the owner is told what of it could not be deleted.
struct Set {
    folder: PathBuf,
    owner: Option<Record>,
    first: bool,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Set>,
    /// The folder being deleted.
    now: Option<PathBuf>,
    running: Option<std::thread::JoinHandle<()>>,
}

/// The longest one folder is looked through, while the others wait for their deletion. One that is
/// not looked through by then stays for good, as one that was written into does.
const LOOK_WITHIN: Duration = Duration::from_secs(30);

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

    /// Has the activity of an agent say something of a folder. Inputs: the record, the folder and
    /// what is told of its place in the project.
    fn tell<'a>(&self, record: &Record, folder: &'a Path, told: impl FnOnce(&'a Path) -> Told<'a>) {
        let place = folder.strip_prefix(&record.root).unwrap_or(folder);
        activity::tell(&self.state, record, told(place), now_ms());
    }

    /// Leaves a folder to the owner when something was written into it after it was decided on, or
    /// that cannot be told. It is not looked through again and can be removed as a leftover.
    /// Nothing can be written there by its old path any more. Inputs: the folder and the record of
    /// its agent. Output: whether it stays.
    fn stays(&self, folder: &Path, owner: Option<&Record>) -> bool {
        let Some(since) = self.notes.since(folder) else {
            return false;
        };
        if !late::written(folder, since, LOOK_WITHIN) {
            self.notes.looked_through(folder);
            return false;
        }
        eprintln!("agents_copy_kept folder={}", folder.display());
        if let Some(record) = owner {
            self.tell(record, folder, Told::CopyAside);
        }
        self.notes.drop(folder);
        true
    }

    /// Deletes the next folder, unless another one has its place by now or it stays. Output: false
    /// once none waits, with the thread's place given up.
    fn deleted_next(&self) -> bool {
        let mut held = self.queue();
        let Some(set) = held.waiting.pop_front() else {
            held.now = None;
            held.running = None;
            return false;
        };
        let Set {
            folder,
            owner,
            first,
        } = set;
        held.now = Some(folder.clone());
        drop(held);
        if !self.notes.has(&folder) {
            self.notes.drop(&folder);
            return true;
        }
        if self.stays(&folder, owner.as_ref()) {
            return true;
        }
        if let Err(code) = self.remove(&folder) {
            eprintln!(
                "agents_copy_removal_left code={code} folder={}",
                folder.display()
            );
            if let Some(record) = owner.filter(|_| first) {
                self.tell(&record, &folder, Told::PartLeft);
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
    /// write, the agent it was made for, and since when what is written into it keeps it, none for
    /// one that goes whatever is in it. Output: where it is now, none when there was none, or why
    /// it is still at its place, whole. One set aside already stays there.
    pub(super) fn set_aside(
        &self,
        folder: &Path,
        into: &Path,
        agent: &str,
        since: Option<Since>,
    ) -> Result<Option<PathBuf>, &'static str> {
        if !is_real(folder)? {
            return Ok(None);
        }
        if self.0.notes.has(folder) {
            return Ok(Some(folder.to_owned()));
        }
        let named = |time| format!("{agent}{REMOVED}{time}");
        let name = self.0.notes.add(folder, named, since);
        let name = name.map_err(|error| why(&error, UNREMOVED))?;
        let aside = into.join(&name);
        super::land::steps::did("move folder");
        move_folder(folder, &aside).map_err(|error| {
            self.0.notes.drop(&aside);
            match error.kind() {
                ErrorKind::ResourceBusy => HOLDS_DISK,
                _ => why(&error, UNREMOVED),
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
        self.set_aside(admin, &copies, agent, None)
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
        self.waits(folder, owner, true);
    }

    fn waits(&self, folder: PathBuf, owner: Option<&Record>, first: bool) {
        assert!(
            self.0.notes.number(&folder).is_some(),
            "only what the host set aside is deleted here"
        );
        let mut held = self.0.queue();
        held.waiting.push_back(Set {
            folder,
            owner: owner.cloned(),
            first,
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
        let held = self.held.look();
        for folder in found {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            let agent = name.rsplit_once(REMOVED).map(|(agent, _)| agent.to_owned());
            let owner = agent.and_then(|agent| held.records.get(&agent));
            self.leaving.waits(folder, owner, false);
        }
    }

    /// Has a git folder an agent no longer works with deleted, out of its admin folder first.
    /// Inputs: the record and the folder, which stays where it is when it cannot be moved.
    pub(super) fn put_away(&self, record: &Record, folder: &Path) {
        let [copies, _] = places(&record.root);
        match self.leaving.set_aside(folder, &copies, &record.id, None) {
            Ok(None) => {}
            Ok(Some(aside)) => self.leaving.add(aside, Some(record)),
            Err(code) => eprintln!("agents_git_folder_left code={code} id={}", record.id),
        }
    }

    /// Sets an agent's worktree and its admin folder aside, each whole, to be deleted meanwhile.
    /// Inputs: the record and since when what is written into the worktree keeps it, as
    /// [`Leaving::set_aside`] takes it. Output: done, or why the worktree or the admin folder is
    /// where it was.
    pub(super) fn set_copy_aside(
        &self,
        record: &Record,
        since: Option<Since>,
    ) -> Result<(), &'static str> {
        let lease = Self::lease(record);
        let [copies, _] = places(&record.root);
        let copy = self
            .leaving
            .set_aside(&lease.path, &copies, &record.id, since)?;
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
