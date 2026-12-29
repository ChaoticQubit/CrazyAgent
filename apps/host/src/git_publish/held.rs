//! The record of a job that holds a project's index or config, kept beside the private folders
//! while the lock is there, so a host that starts after one that died can finish what that
//! one did or take its locks away.

use std::fs::{File, Metadata};
use std::io::Write as _;
use std::os::fd::AsFd as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::{FAILED, files};

const END: &str = "held";
const RECORD_BYTES_MAX: u64 = 64 << 10;
const REF_BYTES_MAX: u64 = 4096;

/// What tells one file from every other on this machine, a later one of its name included.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct Same {
    device: u64,
    number: u64,
    made: Option<(u64, u32)>,
}

impl Same {
    fn of(found: &Metadata) -> Self {
        let made = found.created().ok();
        let made = made.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        Self {
            device: found.dev(),
            number: found.ino(),
            made: made.map(|since| (since.as_secs(), since.subsec_nanos())),
        }
    }
}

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
}

#[derive(Serialize, Deserialize)]
struct Record {
    project: PathBuf,
    branch: String,
    locked: Locked,
    lock: Same,
    /// The commit the branch goes to, once the index that goes with it is whole.
    commit: Option<String>,
}

/// The record of one held lock, removed when dropped.
pub(super) struct Held {
    place: PathBuf,
    record: Record,
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.place);
    }
}

impl Held {
    /// Records a lock a job took. Inputs: the folder records are in, the project, the branch,
    /// the file that is locked and its lock. Output: the record, or the refusal.
    pub(super) fn new(
        folder: &Path,
        project: &Path,
        branch: &str,
        locked: Locked,
        lock: &File,
    ) -> Result<Self, &'static str> {
        let held = Self {
            place: folder.join(format!("{}.{END}", files::random()?)),
            record: Record {
                project: project.to_path_buf(),
                branch: branch.to_owned(),
                locked,
                lock: Same::of(&lock.metadata().map_err(|_| FAILED)?),
                commit: None,
            },
        };
        held.write()?;
        Ok(held)
    }

    /// Records that the lock holds the whole index that goes with a commit.
    pub(super) fn ready(&mut self, commit: &str) -> Result<(), &'static str> {
        assert!(self.record.locked == Locked::Index);
        self.record.commit = Some(commit.to_owned());
        self.write()
    }

    fn write(&self) -> Result<(), &'static str> {
        let bytes = serde_json::to_vec(&self.record).map_err(|_| FAILED)?;
        let next = self.place.with_extension("next");
        File::create(&next)
            .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()))
            .and_then(|()| std::fs::rename(&next, &self.place))
            .map_err(|_| FAILED)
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
        let _ = finished(&record, git.as_fd());
    }
    true
}

/// Puts the index in place when the branch already moved, else removes the locks. Only the
/// very lock the record names is touched, and only a branch lock that holds its commit.
fn finished(record: &Record, git: std::os::fd::BorrowedFd<'_>) -> Result<(), &'static str> {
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
    let name = format!("{leaf}.lock");
    let lock = files::open_plain(git, &name)?;
    let ours = lock.is_some_and(|lock| {
        lock.metadata()
            .is_ok_and(|found| Same::of(&found) == record.lock)
    });
    match (ours, moved) {
        (true, true) => files::rename(git, &name, leaf),
        (true, false) => {
            files::remove(git, &name);
            Ok(())
        }
        (false, _) => Ok(()),
    }
}
