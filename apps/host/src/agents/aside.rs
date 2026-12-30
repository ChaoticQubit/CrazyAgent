//! Folders an agent could write to, on their way out: each is moved aside whole in one step, so
//! what is left at its place is all of it or nothing, and is deleted on a thread of its own.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::activity::{self, Told};
use super::records::Record;
use super::{AgentCaps, discarded_git, now_ms};
use crate::layout::{move_folder, open_up, remove_folder};

/// The refusal of a folder that is no real folder at its own path.
const UNSAFE: &str = "agents_project_folder_unsafe";
/// The refusal of a folder that stays, whole or in part.
pub(super) const UNREMOVED: &str = "agents_copy_remove_failed";
/// The refusal of a folder that stays whole since a disk is mounted in it.
pub(super) const HOLDS_DISK: &str = "agents_copy_holds_disk";

/// What stands between a folder's name and the time in the name it is set aside under.
const REMOVED: &str = "-removed-";

/// Whether a name is one that a folder is set aside under.
pub(super) fn is_aside(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    name.rsplit_once(REMOVED).is_some_and(|(folder, time)| {
        !folder.is_empty() && !time.is_empty() && time.bytes().all(|byte| byte.is_ascii_digit())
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
        true => remove_folder(folder).map_err(|_| UNREMOVED),
        false => Ok(()),
    }
}

/// Moves a folder out of its place, whole and in one step. Inputs: the folder and the one it goes
/// to, on the same disk, which no confined agent can write. Output: where it is now, none when
/// there was none, or why it is still at its place, whole. One set aside already stays there.
pub(super) fn set_aside(folder: &Path, into: &Path) -> Result<Option<PathBuf>, &'static str> {
    if !is_real(folder)? {
        return Ok(None);
    }
    let name = folder.file_name().ok_or(UNSAFE)?;
    if is_aside(name) {
        return Ok(Some(folder.to_owned()));
    }
    let name = name.to_string_lossy();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let aside = into.join(format!("{name}{REMOVED}{nanos}"));
    match move_folder(folder, &aside) {
        Ok(()) => Ok(Some(aside)),
        Err(error) if error.kind() == ErrorKind::ResourceBusy => Err(HOLDS_DISK),
        Err(_) => Err(UNREMOVED),
    }
}

/// A folder to delete, and whose it was with the host's state folder where the owner is to be
/// told what of it stays.
struct Set {
    folder: PathBuf,
    owner: Option<(PathBuf, Record)>,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Set>,
    /// The folder being deleted.
    now: Option<PathBuf>,
    running: Option<std::thread::JoinHandle<()>>,
}

/// The folders set aside that are being deleted, one after the other on one thread, so that no
/// caller waits for a large one. One that a stopped host left is deleted at the next start.
#[derive(Default)]
pub(super) struct Leaving(Arc<Mutex<Queue>>);

fn queue(of: &Mutex<Queue>) -> MutexGuard<'_, Queue> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Leaving {
    /// Has a folder that is set aside deleted. Inputs: the folder, and the state folder and the
    /// record of the agent it was made for, whose activity then says what stays, or none.
    pub(super) fn add(&self, folder: PathBuf, owner: Option<(&Path, &Record)>) {
        assert!(
            folder.file_name().is_some_and(is_aside),
            "only what is set aside is deleted here"
        );
        let owner = owner.map(|(state, record)| (state.to_owned(), record.clone()));
        let mut held = queue(&self.0);
        held.waiting.push_back(Set { folder, owner });
        if held.running.is_some() {
            return;
        }
        let shared = Arc::clone(&self.0);
        held.running = std::thread::Builder::new()
            .name("agent-copy-removal".to_owned())
            .spawn(move || while deleted_next(&shared) {})
            .inspect_err(|error| eprintln!("agents_copy_removal_unstarted {error}"))
            .ok();
    }

    /// Whether a folder is being deleted or waits for it.
    pub(super) fn holds(&self, folder: &Path) -> bool {
        let held = queue(&self.0);
        let waits = held.waiting.iter().any(|set| set.folder == folder);
        waits || held.now.as_deref() == Some(folder)
    }

    /// Waits until everything given so far is deleted or refused.
    #[cfg(test)]
    pub(super) fn wait(&self) {
        let running = queue(&self.0).running.take();
        if let Some(running) = running {
            running.join().expect("the removal's thread");
        }
    }
}

/// Deletes the next folder. Output: false once none waits, with the thread's place given up.
fn deleted_next(shared: &Mutex<Queue>) -> bool {
    let mut held = queue(shared);
    let Some(Set { folder, owner }) = held.waiting.pop_front() else {
        held.now = None;
        held.running = None;
        return false;
    };
    held.now = Some(folder.clone());
    drop(held);
    if let Err(code) = remove_real_folder(&folder) {
        eprintln!(
            "agents_copy_removal_left code={code} folder={}",
            folder.display()
        );
        if let Some((state, record)) = owner {
            let place = folder.strip_prefix(&record.root).unwrap_or(&folder);
            activity::tell(&state, &record, Told::PartLeft(place), now_ms());
        }
    }
    true
}

/// The folders of a project that hold what is set aside.
fn places(root: &Path) -> [PathBuf; 2] {
    let copies = root.join(kernel_common::names::CRAZYAGENT_DIRECTORY);
    [copies.join("worktrees"), root.join(discarded_git::FOLDER)]
}

/// Sets the folder that a project's git has for a worktree aside beside the copies, out of the
/// sight of git, and removes it at once where it cannot be moved. Inputs: the project and the
/// folder. Output: where it is now, none when it is gone, or why some of it is at its place.
pub(super) fn set_admin_aside(root: &Path, admin: &Path) -> Result<Option<PathBuf>, &'static str> {
    let [copies, _] = places(root);
    set_aside(admin, &copies).or_else(|_| remove_real_folder(admin).map(|()| None))
}

impl AgentCaps {
    /// Deletes what was set aside in the projects when the host last stopped, or could not be
    /// deleted before.
    pub(super) fn leave_again(&self) {
        let projects = self.projects.all().unwrap_or_default();
        let roots = projects.iter().filter_map(|id| self.projects.root(id));
        for place in roots.flat_map(|root| places(&root)) {
            for entry in fs::read_dir(place).into_iter().flatten().flatten() {
                if is_aside(&entry.file_name()) {
                    self.leaving.add(entry.path(), None);
                }
            }
        }
    }

    /// Sets an agent's worktree and its admin folder aside, each whole, to be deleted meanwhile.
    /// Input: the record. Output: done, or why the worktree or the admin folder is where it was.
    pub(super) fn set_copy_aside(&self, record: &Record) -> Result<(), &'static str> {
        let lease = Self::lease(record);
        let [copies, _] = places(&record.root);
        let owner = Some((self.layout.state_root(), record));
        if let Some(aside) = set_aside(&lease.path, &copies)? {
            self.leaving.add(aside, owner);
        }
        super::land::steps::at("copy removed");
        if let Some(aside) = set_admin_aside(&record.root, &lease.gitdir)? {
            self.leaving.add(aside, owner);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::is_aside;

    #[test]
    fn only_a_name_with_the_mark_and_a_time_is_one_set_aside() {
        for name in ["ag-1-2-removed-3", "ag-1-removed-2-removed-3"] {
            assert!(is_aside(name.as_ref()), "{name}");
        }
        for name in ["ag-1-2", "-removed-3", "ag-1-removed-", "ag-1-removed-x"] {
            assert!(!is_aside(name.as_ref()), "{name}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_locked_against_its_own_move_is_set_aside_whole() {
        use kernel_processes::spawn_gate;
        for lock in [
            &["/usr/bin/chflags", "uchg"][..],
            &["/bin/chmod", "+a", "everyone deny delete"],
            &["/bin/chmod", "000"],
        ] {
            let held = tempfile::tempdir().expect("a folder");
            let place = held.path().canonicalize().expect("its place");
            let folder = place.join("ag-1");
            std::fs::create_dir(&folder).expect("a folder");
            std::fs::write(folder.join("work"), "work").expect("a file");
            let mut command = std::process::Command::new(lock[0]);
            let locked = spawn_gate::status(command.args(&lock[1..]).arg(&folder));
            assert!(locked.expect("a lock").success(), "{lock:?}");
            let aside = super::set_aside(&folder, &place).expect("set aside");
            let aside = aside.expect("a folder");
            assert!(!folder.exists(), "{lock:?}");
            let work = std::fs::read_to_string(aside.join("work"));
            assert_eq!(work.expect("the work"), "work", "{lock:?}");
            super::remove_real_folder(&aside).expect("removed");
            assert!(!aside.exists(), "{lock:?}");
        }
    }
}
