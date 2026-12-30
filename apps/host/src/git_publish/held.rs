//! git's own lock on a project's index or config while a job holds it, and the record of that
//! beside the private folders, so a host that starts after one that died can finish what that
//! one did or take its locks away.

use std::fs::{File, Permissions};
use std::io::{Read as _, Write as _};
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use super::{FAILED, GitPublish, files};
use crate::own_lock::{self, Same, tells_apart, unnamed};

const END: &str = "held";
const RECORD_BYTES_MAX: u64 = 64 << 10;
const REF_BYTES_MAX: u64 = 4096;

const NEW: OFlags = OFlags::RDWR
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// The file of a git folder a job locks.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Locked {
    Index,
    Config,
}

impl Locked {
    /// The file's name.
    pub(super) fn leaf(self) -> &'static str {
        match self {
            Self::Index => "index",
            Self::Config => "config",
        }
    }

    /// The name of git's lock on it.
    fn lock(self) -> String {
        format!("{}.lock", self.leaf())
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    project: PathBuf,
    branch: String,
    locked: Locked,
    /// The lock, none until it is made.
    lock: Option<Same>,
    /// The commit the branch goes to, once the index that goes with it is whole.
    commit: Option<String>,
}

impl Record {
    /// Whether a file at the lock's name is the lock this record is of. One it does not name yet
    /// is known by its mode alone, so only on a disk that keeps modes. Inputs: the file, the
    /// git folder and the name of the job.
    fn names(&self, found: &File, git: BorrowedFd<'_>, job: &str) -> std::io::Result<bool> {
        match self.lock {
            Some(lock) => Ok(Same::of(found)? == lock),
            None => Ok(unnamed(found)? && tells_apart(git, job)?),
        }
    }
}

/// Why a file was not locked.
pub(super) enum Refused {
    /// Another git holds it, or left its lock.
    Taken,
    /// A lock could not be known again on its disk ([`tells_apart`]).
    Disk,
    Failed,
}

/// The lock on one file of a project's git folder, and its record. Both go when this is dropped.
pub(super) struct Held {
    git: OwnedFd,
    file: File,
    /// What the lock was filled with.
    whole: Option<Vec<u8>>,
    noted: Noted,
}

/// A record on disk, removed when dropped unless the project's disk is not attached any more.
struct Noted {
    place: PathBuf,
    record: Record,
}

impl Drop for Noted {
    fn drop(&mut self) {
        if !own_lock::detached(&self.record.project) {
            let _ = std::fs::remove_file(&self.place);
        }
    }
}

/// The name of the job a record is of. Input: where the record is.
fn job(place: &Path) -> String {
    let name = place.file_stem().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

impl Noted {
    fn write(&self) -> Result<(), &'static str> {
        let bytes = serde_json::to_vec(&self.record).map_err(|_| FAILED)?;
        let next = self.place.with_extension("next");
        File::create(&next)
            .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()))
            .and_then(|()| std::fs::rename(&next, &self.place))
            .map_err(|_| FAILED)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if self.named().is_some() {
            files::remove(self.git.as_fd(), &self.noted.record.locked.lock());
        }
    }
}

impl Held {
    /// Locks a file the way git does: its lock is a new file made under git's own name for it
    /// and has no other name before or after. That it is about to be made is on record first.
    /// Inputs: the provider, the folder records are in, the project and its git folder, the
    /// branch and the file. Output: the lock, or why there is none.
    pub(super) fn take(
        publish: &GitPublish<'_>,
        records: &Path,
        (project, git): (&Path, BorrowedFd<'_>),
        branch: &str,
        locked: Locked,
    ) -> Result<Self, Refused> {
        let failed = |_| Refused::Failed;
        let name = files::random().map_err(failed)?;
        let noted = Noted {
            place: records.join(format!("{name}.{END}")),
            record: Record {
                project: project.to_path_buf(),
                branch: branch.to_owned(),
                locked,
                lock: None,
                commit: None,
            },
        };
        let owned = git.try_clone_to_owned().map_err(|_| Refused::Failed)?;
        noted.write().map_err(failed)?;
        publish.reached("noted");
        match tells_apart(git, &name) {
            Ok(true) => {}
            Ok(false) => return Err(Refused::Disk),
            Err(_) => return Err(Refused::Failed),
        }
        let file = match rustix::fs::openat(git, locked.lock(), NEW, Mode::RWXU) {
            Ok(file) => File::from(file),
            Err(Errno::EXIST) => return Err(Refused::Taken),
            Err(_) => return Err(Refused::Failed),
        };
        let mut held = Self {
            git: owned,
            file,
            whole: None,
            noted,
        };
        let made = Same::of(&held.file).map_err(|_| Refused::Failed)?;
        held.noted.record.lock = Some(made);
        publish.reached("made");
        held.noted.write().map_err(failed)?;
        publish.reached("held");
        held.file
            .set_permissions(Permissions::from_mode(0o600))
            .map_err(|_| Refused::Failed)?;
        Ok(held)
    }

    /// The file at the lock's name, open to read, when it is still this lock.
    fn named(&self) -> Option<File> {
        let record = &self.noted.record;
        let found = files::open_plain(self.git.as_fd(), &record.locked.lock()).ok()??;
        let ours = record.names(&found, self.git.as_fd(), &job(&self.noted.place));
        matches!(ours, Ok(true)).then_some(found)
    }

    /// Writes what the locked file becomes, with the mode that file has, or, for one that is
    /// not there yet, the mode git gave `HEAD`.
    pub(super) fn fill(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        assert!(self.whole.is_none());
        let mode = |name: &str| -> Result<Option<u32>, &'static str> {
            let found = files::open_plain(self.git.as_fd(), name)?;
            let found = found.map(|file| file.metadata()).transpose();
            Ok(found.map_err(|_| FAILED)?.map(|about| about.mode()))
        };
        let mode = match mode(self.noted.record.locked.leaf())? {
            Some(mode) => mode & 0o777,
            None => mode("HEAD")?.unwrap_or(0o600) & 0o666,
        };
        self.file
            .set_permissions(Permissions::from_mode(mode | 0o400))
            .and_then(|()| self.file.write_all(bytes))
            .and_then(|()| self.file.sync_all())
            .map_err(|_| FAILED)?;
        self.whole = Some(bytes.to_vec());
        Ok(())
    }

    /// Whether the lock is still this very file, has no other name and holds, byte for byte,
    /// what it was filled with.
    fn alone(&self) -> bool {
        let (Some(whole), Some(found)) = (&self.whole, self.named()) else {
            return false;
        };
        let one = found.metadata().is_ok_and(|about| about.nlink() == 1);
        let mut bytes = Vec::new();
        let read = found.take(whole.len() as u64 + 1).read_to_end(&mut bytes);
        one && read.is_ok() && bytes == *whole
    }

    /// Records that the lock holds the whole index that goes with a commit.
    pub(super) fn ready(&mut self, commit: &str) -> Result<(), &'static str> {
        assert!(self.noted.record.locked == Locked::Index && self.whole.is_some());
        self.noted.record.commit = Some(commit.to_owned());
        self.noted.write()
    }

    /// Puts the filled lock in the place of the file it locks. Output: done, or the refusal,
    /// with that file as it was, when anything but this host has written the lock.
    pub(super) fn put(self) -> Result<(), &'static str> {
        if !self.alone() {
            return Err(FAILED);
        }
        let locked = self.noted.record.locked;
        files::rename(self.git.as_fd(), &locked.lock(), locked.leaf())
    }
}

/// Settles every job a stopped host left and removes its private folders. A record whose
/// project cannot be opened now stays for the next start. Input: the folder both are in.
pub(super) fn settle(folder: &Path) {
    let left = std::fs::read_dir(folder).into_iter().flatten().flatten();
    for entry in left {
        let place = entry.path();
        let private = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if private {
            let _ = std::fs::remove_dir_all(place);
        } else if done_with(&place) {
            let _ = std::fs::remove_file(place);
        }
    }
}

/// Whether a loose file may go: anything but a record whose project cannot be opened.
fn done_with(place: &Path) -> bool {
    place.extension() != Some(std::ffi::OsStr::new(END)) || settled(place)
}

fn settled(place: &Path) -> bool {
    let small = std::fs::metadata(place).is_ok_and(|found| found.len() <= RECORD_BYTES_MAX);
    let record = std::fs::read(place)
        .ok()
        .filter(|_| small)
        .and_then(|bytes| serde_json::from_slice::<Record>(&bytes).ok());
    let Some(record) = record else {
        return true;
    };
    let Ok(top) = files::folder(&record.project) else {
        return false;
    };
    if let Ok(Some(git)) = files::inside(top.as_fd(), ".git") {
        let _ = finished(&record, git.as_fd(), &job(place));
    }
    true
}

/// Puts the index in place when the branch already moved, else removes the locks. Only the
/// very lock the record names is touched, and only a branch lock that holds its commit. Inputs:
/// the record, the git folder and the name of the job.
fn finished(record: &Record, git: BorrowedFd<'_>, job: &str) -> Result<(), &'static str> {
    files::remove(git, &own_lock::probe(job));
    let mut moved = false;
    if let Some(commit) = &record.commit
        && let Some((at, leaf)) = files::ref_place(git, &record.branch, false)?
    {
        let holds = |name: &str| {
            files::read(at.as_fd(), name, REF_BYTES_MAX, FAILED).is_ok_and(|bytes| {
                bytes.is_some_and(|bytes| bytes.trim_ascii() == commit.as_bytes())
            })
        };
        moved = holds(leaf);
        let lock = format!("{leaf}.lock");
        if holds(&lock) {
            files::remove(at.as_fd(), &lock);
        }
    }
    let leaf = record.locked.leaf();
    let name = record.locked.lock();
    let lock = files::open_plain(git, &name)?;
    let ours = lock.is_some_and(|lock| matches!(record.names(&lock, git, job), Ok(true)));
    match (ours, moved) {
        (true, true) => files::rename(git, &name, leaf),
        (true, false) => {
            files::remove(git, &name);
            Ok(())
        }
        (false, _) => Ok(()),
    }
}
