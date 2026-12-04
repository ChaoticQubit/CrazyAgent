//! Folders a projects home move holds for the whole call, and the check that a new home
//! sits outside the state root and apart from the old home.

use super::refused;
use crate::StorageError;
use std::path::Path;

#[cfg(all(test, unix))]
thread_local! {
    static BETWEEN_SCOPE_CHAINS: super::walk::TestStep = const { std::cell::RefCell::new(None) };
}

/// The most folders a walk up a held folder's `..` chain visits before it gives up.
#[cfg(unix)]
const CHAIN_MAX: usize = 4096;

/// A folder's device and inode, as the platform's stat gives them.
#[cfg(unix)]
type FolderId = (rustix::fs::Dev, u64);

/// The id of a stat. Input: the stat. Output: its device and inode.
#[cfg(unix)]
fn folder_id(stat: &rustix::fs::Stat) -> FolderId {
    (stat.st_dev, stat.st_ino)
}

/// A folder a home move holds for the whole call. Unix: opened once with no link followed
/// in any part, so every later step works under the handle and never resolves the path
/// again. Windows: its path, each folder move opening the home as itself.
pub struct Held {
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
    #[cfg(windows)]
    path: std::path::PathBuf,
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Held")
    }
}

/// Opens a path below a folder one part at a time, following no link in any part, so a
/// folder swapped for a link is refused, not followed. Inputs: the folder's path, the
/// plain names below it and the last part's flags. Output: the descriptor, or `EINVAL`
/// for a part that is not a plain name.
#[cfg(unix)]
fn open_beneath(
    base: &Path,
    below: &Path,
    last: rustix::fs::OFlags,
) -> rustix::io::Result<std::os::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags};
    use std::path::Component;
    const FOLDER: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    let parts = below
        .components()
        .map(|part| match part {
            Component::Normal(name) => Ok(name),
            _ => Err(rustix::io::Errno::INVAL),
        })
        .collect::<rustix::io::Result<Vec<_>>>()?;
    let mut opened = rustix::fs::open(base, FOLDER, Mode::empty())?;
    for (index, name) in parts.iter().enumerate() {
        let flags = if index + 1 == parts.len() {
            last
        } else {
            FOLDER
        };
        opened = rustix::fs::openat(&opened, *name, flags, Mode::empty())?;
    }
    Ok(opened)
}

/// Opens a folder for a home move to hold. Input: the canonical path. Output: the held
/// folder, or `fs_link` for a link in any part, `fs_owner` for a folder another user owns,
/// or `fs_move_failed`.
#[cfg(unix)]
pub fn hold(path: &Path) -> Result<Held, StorageError> {
    use rustix::fs::OFlags;
    use rustix::io::Errno;
    let below = path
        .strip_prefix("/")
        .map_err(|_| refused("fs_move_failed"))?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = open_beneath(Path::new("/"), below, flags).map_err(|errno| {
        if matches!(errno, Errno::LOOP | Errno::NOTDIR) {
            refused("fs_link")
        } else {
            eprintln!("home_move_hold_failed errno={}", errno.raw_os_error());
            refused("fs_move_failed")
        }
    })?;
    let stat = rustix::fs::fstat(&fd).map_err(|_| refused("fs_move_failed"))?;
    if stat.st_uid != rustix::process::geteuid().as_raw() {
        return Err(refused("fs_owner"));
    }
    Ok(Held { fd })
}

/// Holds a folder for a home move on Windows: a real folder, no link or junction. Input:
/// the canonical path. Output: the held folder, `fs_link`, or `fs_move_failed`.
#[cfg(windows)]
pub fn hold(path: &Path) -> Result<Held, StorageError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|_| refused("fs_move_failed"))?;
    if metadata.file_type().is_symlink() {
        return Err(refused("fs_link"));
    }
    if !metadata.is_dir() {
        return Err(refused("fs_move_failed"));
    }
    Ok(Held {
        path: path.to_path_buf(),
    })
}

/// The device and inode of a held folder and of each folder above it up to the root,
/// walked through `..` from its handle, never by path. Input: the held folder. Output: the
/// ids, the folder's own first, or `fs_move_failed`.
#[cfg(unix)]
fn chain(held: &Held) -> Result<Vec<FolderId>, StorageError> {
    use rustix::fs::{Mode, OFlags};
    let failed = |_| refused("fs_move_failed");
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut ids = vec![folder_id(&rustix::fs::fstat(&held.fd).map_err(failed)?)];
    let mut at = rustix::fs::openat(&held.fd, "..", flags, Mode::empty()).map_err(failed)?;
    while ids.len() < CHAIN_MAX {
        let next = folder_id(&rustix::fs::fstat(&at).map_err(failed)?);
        if ids.last() == Some(&next) {
            return Ok(ids);
        }
        ids.push(next);
        at = rustix::fs::openat(&at, "..", flags, Mode::empty()).map_err(failed)?;
    }
    Err(refused("fs_move_failed"))
}

/// Refuses a new home that is the state root or inside it, or that is the old home, inside
/// it or holding it, read from the held folders at use time. Inputs: the held old home,
/// the held new home and the state root. Output: Ok, or `fs_scope`.
#[cfg(unix)]
pub fn check_scope(from: &Held, to: &Held, state_root: &Path) -> Result<(), StorageError> {
    let state = rustix::fs::stat(state_root).map_err(|_| refused("fs_move_failed"))?;
    let state = folder_id(&state);
    let target = chain(to)?;
    #[cfg(test)]
    super::walk::run_step(&BETWEEN_SCOPE_CHAINS);
    let home = chain(from)?;
    assert!(!target.is_empty() && !home.is_empty());
    if target.contains(&state) || target.contains(&home[0]) || home.contains(&target[0]) {
        return Err(refused("fs_scope"));
    }
    Ok(())
}

/// Refuses a new home that is the state root or inside it, the old home, inside it or
/// holding it, or on another drive, which Windows does not move a home to yet. Inputs: the
/// held old home, the held new home and the state root. Output: Ok, `fs_scope` or
/// `home_move_other_drive`.
#[cfg(windows)]
pub fn check_scope(from: &Held, to: &Held, state_root: &Path) -> Result<(), StorageError> {
    /// The drive part of a path. Input: the path. Output: its first part.
    fn drive(path: &Path) -> Option<std::path::Component<'_>> {
        path.components().next()
    }
    if to.path.starts_with(state_root)
        || to.path.starts_with(&from.path)
        || from.path.starts_with(&to.path)
    {
        return Err(refused("fs_scope"));
    }
    if drive(&to.path) != drive(&from.path) {
        return Err(refused("home_move_other_drive"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
