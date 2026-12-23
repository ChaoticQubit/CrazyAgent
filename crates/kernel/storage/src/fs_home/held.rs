//! Folders a projects home move holds for the whole call, and the check that a new home
//! sits outside the state root and apart from the old home.

use super::refused;
use crate::StorageError;
use std::path::{Path, PathBuf};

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
/// again. Windows: the handle `hold` opened on the folder as itself, and its path.
pub struct Held {
    #[cfg(unix)]
    pub(super) fd: std::os::fd::OwnedFd,
    #[cfg(windows)]
    pub(super) handle: std::fs::File,
    pub(super) path: PathBuf,
}

impl Held {
    /// Whether the held folder's path still names it, read with no link followed in its
    /// last part. Output: true when the path's device and inode are the held folder's.
    #[cfg(unix)]
    pub(crate) fn in_place(&self) -> bool {
        let at_path = rustix::fs::statat(
            rustix::fs::CWD,
            &self.path,
            rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
        );
        match (rustix::fs::fstat(&self.fd), at_path) {
            (Ok(fd), Ok(path)) => folder_id(&fd) == folder_id(&path),
            _ => false,
        }
    }

    /// Whether the held folder's path still names it on Windows, read by opening the path as
    /// itself, a reparse point not followed. Output: true when the entry there has the held
    /// handle's volume and file id.
    #[cfg(windows)]
    pub(crate) fn in_place(&self) -> bool {
        use super::move_dir::platform::{FILE_READ_ATTRIBUTES, opened};
        let Ok(at_path) = opened(&self.path, FILE_READ_ATTRIBUTES, "in_place") else {
            return false;
        };
        crazyagent_win_sandbox::private::same(&self.handle, &at_path).unwrap_or(false)
    }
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
    Ok(Held {
        fd,
        path: path.to_path_buf(),
    })
}

/// Holds a folder for a home move on Windows through one handle opened as itself with list
/// access, the handle a move's copy then walks: a real folder, no reparse point, and a
/// trusted owner. Unix accepts only a folder the engine's own user owns; Windows also
/// accepts SYSTEM, the administrators or TrustedInstaller, who can change any folder anyway.
/// Input: the canonical path. Output: the held folder, `fs_link`, `fs_owner`, or `fs_move_failed`.
#[cfg(windows)]
pub fn hold(path: &Path) -> Result<Held, StorageError> {
    use super::move_dir::platform::{READ_CONTROL, opened};
    use super::platform::FOLDER_READ;
    use crazyagent_win_sandbox::{dacl, private};
    let folder =
        opened(path, READ_CONTROL | FOLDER_READ, "hold").map_err(|_| refused("fs_move_failed"))?;
    let facts = private::facts(&folder).map_err(|_| refused("fs_move_failed"))?;
    if facts.reparse {
        return Err(refused("fs_link"));
    }
    if !folder
        .metadata()
        .map_err(|_| refused("fs_move_failed"))?
        .is_dir()
    {
        return Err(refused("fs_move_failed"));
    }
    let user = private::user_sid().map_err(|_| refused("fs_move_failed"))?;
    if !dacl::trusted_owner(&facts.owner, &user) {
        return Err(refused("fs_owner"));
    }
    Ok(Held {
        handle: folder,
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

/// Refuses a new home that is the state root or inside it, read from the held folder at use
/// time. Callers pass a `std::fs::canonicalize` state root. Inputs: the held new home and
/// the state root. Output: Ok, `fs_scope` or `fs_move_failed`.
#[cfg(unix)]
pub(crate) fn check_target(to: &Held, state_root: &Path) -> Result<(), StorageError> {
    let state = rustix::fs::stat(state_root).map_err(|_| refused("fs_move_failed"))?;
    if chain(to)?.contains(&folder_id(&state)) {
        return Err(refused("fs_scope"));
    }
    Ok(())
}

/// Refuses a new home that is the state root or inside it, or that is the old home, inside
/// it or holding it, read from the held folders at use time, each walked twice so a folder
/// moved between the walks is refused. Callers pass `std::fs::canonicalize` paths for both
/// homes and the state root. Inputs: both held homes and the state root. Output: Ok,
/// `fs_scope` or `fs_move_failed`.
#[cfg(unix)]
pub fn check_scope(from: &Held, to: &Held, state_root: &Path) -> Result<(), StorageError> {
    check_apart(from, to)?;
    check_target(to, state_root)
}

/// Refuses two held homes that are one folder or nest, read as [`check_scope`] reads them.
/// Inputs: both held homes. Output: Ok, `fs_scope` or `fs_move_failed`.
#[cfg(unix)]
pub(crate) fn check_apart(from: &Held, to: &Held) -> Result<(), StorageError> {
    let target = chain(to)?;
    #[cfg(test)]
    super::walk::run_step(&BETWEEN_SCOPE_CHAINS);
    let home = chain(from)?;
    if chain(to)? != target || chain(from)? != home {
        return Err(refused("fs_scope"));
    }
    assert!(!target.is_empty() && !home.is_empty());
    if target.contains(&home[0]) || home.contains(&target[0]) {
        return Err(refused("fs_scope"));
    }
    Ok(())
}

/// Refuses a path that is not its own `std::fs::canonicalize` spelling, so a prefix test
/// compares one spelling of each folder. Input: the path. Output: Ok, `fs_scope` for
/// another spelling, or `fs_move_failed` when it cannot be resolved.
#[cfg(windows)]
fn canonical(path: &Path) -> Result<(), StorageError> {
    let resolved = std::fs::canonicalize(path).map_err(|_| refused("fs_move_failed"))?;
    if resolved == path {
        Ok(())
    } else {
        Err(refused("fs_scope"))
    }
}

/// Refuses a new home that is the state root or inside it, by path, both paths first
/// checked as their canonical spelling. Callers pass a `std::fs::canonicalize` state root.
/// Inputs: the held new home and the state root. Output: Ok, `fs_scope` or
/// `fs_move_failed`.
#[cfg(windows)]
pub(crate) fn check_target(to: &Held, state_root: &Path) -> Result<(), StorageError> {
    canonical(&to.path)?;
    canonical(state_root)?;
    if to.path.starts_with(state_root) {
        return Err(refused("fs_scope"));
    }
    Ok(())
}

/// Refuses a new home that is the state root or inside it, or that is the old home, inside
/// it or holding it, every path first checked as its canonical spelling. Callers pass
/// `std::fs::canonicalize` paths for both homes and the state root. Inputs: both held homes
/// and the state root. Output: Ok, `fs_scope` or `fs_move_failed`.
#[cfg(windows)]
pub fn check_scope(from: &Held, to: &Held, state_root: &Path) -> Result<(), StorageError> {
    check_target(to, state_root)?;
    check_apart(from, to)
}

/// Refuses two held homes that are one folder or nest, both paths first checked as their
/// canonical spelling. Inputs: both held homes. Output: Ok, `fs_scope` or `fs_move_failed`.
#[cfg(windows)]
pub(crate) fn check_apart(from: &Held, to: &Held) -> Result<(), StorageError> {
    canonical(&from.path)?;
    canonical(&to.path)?;
    if to.path.starts_with(&from.path) || from.path.starts_with(&to.path) {
        return Err(refused("fs_scope"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
