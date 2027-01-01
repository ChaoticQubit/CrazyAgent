//! What tells a lock file this host makes in a git folder from another git's, and whether the
//! disk the folder is on lets the two be told apart.

use std::fs::File;
use std::io;
use std::path::Path;
use std::time::UNIX_EPOCH;

use kernel_storage::folder::told;
use serde::{Deserialize, Serialize};

/// What tells one file from a later one of its name. The number of its device is no part of it,
/// since that is another one once the disk is attached again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Same {
    number: u64,
    made: Option<(u64, u32)>,
}

impl Same {
    pub(crate) fn of(file: &File) -> io::Result<Self> {
        let (found, told) = (file.metadata()?, told(file)?);
        let made = found.created().ok();
        let made = made.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        Ok(Self {
            number: disk::number(told.number, found.len()),
            made: made.map(|since| (since.as_secs(), since.subsec_nanos())),
        })
    }
}

/// Whether a file has the rights of a lock this host has made and no list names yet, its owner's
/// alone in a way no git gives a file ([`kernel_storage::folder::Told::private`]). On Windows,
/// where such a lock never has a second name, one that has is none.
pub(crate) fn unnamed(file: &File) -> io::Result<bool> {
    let told = told(file)?;
    Ok(disk::private(told.private) && (cfg!(unix) || told.names == 1))
}

/// Whether the disk of a project looks not to be attached: neither the project's folder nor the
/// one it is in is there. Input: the project's folder.
pub(crate) fn detached(project: &Path) -> bool {
    !project.exists() && project.parent().is_some_and(|above| !above.exists())
}

/// The name of the file [`tells_apart`] makes. Input: the name of the change or job.
pub(crate) fn probe(name: &str) -> String {
    format!("crazyagent-probe-{name}")
}

/// Whether the disk a git folder is on keeps the rights of a file and one number for it from its
/// making on, which Windows says of a disk by its kind. Input: the git folder. Output: the answer.
#[cfg(windows)]
pub(crate) fn tells_apart(git: &kernel_storage::folder::Below, _name: &str) -> io::Result<bool> {
    Ok(git.tells_apart())
}

/// Whether the disk a git folder is on keeps the mode of a file and one number for it from its
/// making on, empty or not. On exFAT and FAT32 it does neither, so a lock made there could not
/// be known again. It is found out on a file of its own, which is gone after. Inputs: the git
/// folder and the name of the change or job. Output: the answer, or the error of the file.
#[cfg(unix)]
pub(crate) fn tells_apart(git: impl std::os::fd::AsFd, name: &str) -> io::Result<bool> {
    use std::io::Write as _;
    use std::os::unix::fs::MetadataExt as _;

    use rustix::fs::{AtFlags, Mode, OFlags};

    const ALONE: u32 = 0o600;
    const PLAIN: OFlags = OFlags::NOFOLLOW.union(OFlags::CLOEXEC);
    let (git, name) = (git.as_fd(), probe(name));
    let remove = || rustix::fs::unlinkat(git, &name, AtFlags::empty());
    let _ = remove();
    let new = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | PLAIN;
    let mut made = File::from(rustix::fs::openat(
        git,
        &name,
        new,
        Mode::from_raw_mode(0o600),
    )?);
    let mut told = || -> io::Result<bool> {
        let first = Same::of(&made)?;
        let holds = || -> io::Result<bool> {
            let found = rustix::fs::openat(git, &name, OFlags::RDONLY | PLAIN, Mode::empty())?;
            let found = File::from(found);
            let mode = disk::mode(found.metadata()?.mode() & 0o777);
            Ok(Same::of(&found)? == first && mode == ALONE)
        };
        if !holds()? {
            return Ok(false);
        }
        made.write_all(b"\n")?;
        holds()
    };
    let told = told();
    remove()?;
    told
}

#[cfg(not(test))]
mod disk {
    pub(super) fn number(found: u64, _: u64) -> u64 {
        found
    }

    pub(super) fn private(found: bool) -> bool {
        found
    }

    #[cfg(unix)]
    pub(super) fn mode(found: u32) -> u32 {
        found
    }
}

/// Lets a row have the disk of its thread be as exFAT and FAT32 are.
#[cfg(test)]
pub(crate) mod disk {
    use std::cell::Cell;

    thread_local! {
        static LOOKS: Cell<Option<u64>> = const { Cell::new(None) };
    }

    /// Has every file of this thread's disk show one mode, and an empty one another number at
    /// each look, while `run` runs.
    pub(crate) fn plain<T>(run: impl FnOnce() -> T) -> T {
        LOOKS.set(Some(u64::MAX));
        let done = run();
        LOOKS.set(None);
        done
    }

    pub(super) fn number(found: u64, size: u64) -> u64 {
        match LOOKS.get() {
            Some(last) if size == 0 => {
                LOOKS.set(Some(last - 1));
                last
            }
            _ => found,
        }
    }

    pub(super) fn private(found: bool) -> bool {
        found || LOOKS.get().is_some()
    }

    #[cfg(unix)]
    pub(super) fn mode(found: u32) -> u32 {
        LOOKS.get().map_or(found, |_| 0o700)
    }
}
