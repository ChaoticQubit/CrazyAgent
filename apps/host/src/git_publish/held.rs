//! The record of a commit that holds a project's index, kept beside the private folders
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

#[derive(Serialize, Deserialize)]
struct Record {
    project: PathBuf,
    branch: String,
    index: Same,
    /// The commit the branch goes to, once the index that goes with it is whole.
    commit: Option<String>,
}

/// The record of one commit, removed when dropped.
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
    /// Records the index lock a commit took. Inputs: the folder records are in, the project,
    /// the branch and the lock. Output: the record, or the refusal.
    pub(super) fn new(
        folder: &Path,
        project: &Path,
        branch: &str,
        lock: &File,
    ) -> Result<Self, &'static str> {
        let held = Self {
            place: folder.join(format!("{}.{END}", files::random()?)),
            record: Record {
                project: project.to_path_buf(),
                branch: branch.to_owned(),
                index: Same::of(&lock.metadata().map_err(|_| FAILED)?),
                commit: None,
            },
        };
        held.write()?;
        Ok(held)
    }

    /// Records that the lock holds the whole index that goes with a commit.
    pub(super) fn ready(&mut self, commit: &str) -> Result<(), &'static str> {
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

/// Settles every commit a stopped host left and removes its private folders. A record whose
/// project cannot be opened now stays for the next start. Input: the folder both are in.
pub(super) fn settle(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let place = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = std::fs::remove_dir_all(&place);
        } else if place.extension().is_none_or(|end| end != END) || settled(&place) {
            let _ = std::fs::remove_file(&place);
        }
    }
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
    let lock = files::open_plain(git, "index.lock")?;
    let ours = lock.is_some_and(|lock| {
        lock.metadata()
            .is_ok_and(|found| Same::of(&found) == record.index)
    });
    match (ours, moved) {
        (true, true) => files::rename(git, "index.lock", "index"),
        (true, false) => {
            files::remove(git, "index.lock");
            Ok(())
        }
        (false, _) => Ok(()),
    }
}
