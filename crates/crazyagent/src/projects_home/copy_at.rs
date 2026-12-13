use super::intake::Tally;
#[cfg(unix)]
use super::platform::Tree;
use super::refused;
#[cfg(unix)]
use super::walk::{self, Spot};
use crate::engine::EngineError;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Where a test stops or bends a home move's copy, set on the thread that runs it.
#[cfg(all(test, unix))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seam {
    Copy,
    FailCheck,
    StopBeforePlace,
}

#[cfg(all(test, unix))]
thread_local! {
    pub(crate) static SEAM: std::cell::Cell<Option<Seam>> = const { std::cell::Cell::new(None) };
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
pub(crate) struct Held {
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
    path: PathBuf,
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Held")
    }
}

/// Opens a folder for a home move to hold. Input: the canonical path. Output: the held
/// folder, or `fs_link` for a link in any part, `fs_owner` for a folder another user owns,
/// or `fs_move_failed`.
#[cfg(unix)]
pub(crate) fn hold(path: &Path) -> Result<Held, EngineError> {
    use rustix::fs::OFlags;
    use rustix::io::Errno;
    let below = path
        .strip_prefix("/")
        .map_err(|_| refused("fs_move_failed"))?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = crate::platform::open_beneath(Path::new("/"), below, flags).map_err(|errno| {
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

/// Holds a folder for a home move on Windows: a real folder, no link or junction. Each
/// folder move then opens the home and the folder as themselves through the kernel's
/// checked handle move. Input: the canonical path. Output: the held folder, `fs_link`, or
/// `fs_move_failed`.
#[cfg(windows)]
pub(crate) fn hold(path: &Path) -> Result<Held, EngineError> {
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
fn chain(held: &Held) -> Result<Vec<FolderId>, EngineError> {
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

/// Refuses a new home that is the engine's data folder or inside it, or that is the old
/// home, inside it or holding it, read from the held folders at use time. Inputs: the held
/// old home, the held new home and the engine data folder. Output: Ok, or `fs_scope`.
#[cfg(unix)]
pub(crate) fn check_scope(from: &Held, to: &Held, engine_root: &Path) -> Result<(), EngineError> {
    let engine = rustix::fs::stat(engine_root).map_err(|_| refused("fs_move_failed"))?;
    let engine = folder_id(&engine);
    let target = chain(to)?;
    let home = chain(from)?;
    assert!(!target.is_empty() && !home.is_empty());
    if target.contains(&engine) || target.contains(&home[0]) || home.contains(&target[0]) {
        return Err(refused("fs_scope"));
    }
    Ok(())
}

/// Refuses a new home that is the engine's data folder or inside it, the old home, inside
/// it or holding it, or on another drive, which Windows does not move a home to yet.
/// Inputs: the held old home, the held new home and the engine data folder. Output: Ok,
/// `fs_scope` or `home_move_other_drive`.
#[cfg(windows)]
pub(crate) fn check_scope(from: &Held, to: &Held, engine_root: &Path) -> Result<(), EngineError> {
    /// The drive part of a path. Input: the path. Output: its first part.
    fn drive(path: &Path) -> Option<std::path::Component<'_>> {
        path.components().next()
    }
    if to.path.starts_with(engine_root)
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

/// The planned folders a pending home move landed: each a real folder in the new home and
/// gone from the old one, read by path as a settle reads them. Inputs: the old home, the
/// new home and the planned names. Output: the names that arrived.
pub(crate) fn arrived<'a>(origin: &Path, target: &Path, folders: &'a [String]) -> Vec<&'a OsStr> {
    folders
        .iter()
        .map(OsStr::new)
        .filter(|name| {
            std::fs::symlink_metadata(target.join(name))
                .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink())
                && std::fs::symlink_metadata(origin.join(name)).is_err()
        })
        .collect()
}

/// How one folder of a home move went: renamed between the held homes, or copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Went {
    Renamed,
    #[cfg(unix)]
    Copied,
}

/// Moves each named folder from the held old home into the held new home: a rename on one
/// volume, else a checked copy whose source is cleared only after the check, putting every
/// moved folder back when one fails or when the new home's path no longer names the held
/// folder, so the home saved after the move is the one the folders landed in. A copy's
/// staging is named by [`home_staging`] for the move's exchange. Inputs: both held homes,
/// the folder names, the exchange and the tally. Output: Ok when all moved, `fs_scope` for
/// a new home moved away, else the code of 2.4.4's home move.
pub(crate) fn move_folders(
    from: &Held,
    to: &Held,
    folders: &[String],
    exchange: u64,
    tally: &Tally,
) -> Result<(), EngineError> {
    let staging = home_staging(exchange);
    let mut moved: Vec<(&String, Went)> = Vec::with_capacity(folders.len());
    let mut failure = None;
    for name in folders {
        match move_one(from, to, name, &staging, tally) {
            Ok(went) => moved.push((name, went)),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    let failure = failure.or_else(|| (!in_place(to)).then(|| refused("fs_scope")));
    let Some(failure) = failure else {
        assert_eq!(moved.len(), folders.len());
        return Ok(());
    };
    for (back, went) in moved.into_iter().rev() {
        if put_back(from, to, back, went, &staging).is_err() {
            return Err(refused("home_move_partial"));
        }
    }
    Err(failure)
}

/// The staging prefix of a home move's copies: the add prefix, `h`, the move's exchange as
/// 16 hex digits and `-`, so a settle sweeps only the staging its own move made. Input:
/// the exchange. Output: the prefix.
pub(crate) fn home_staging(exchange: u64) -> String {
    let staging = format!("{}h{exchange:016x}-", super::intake::ADD_STAGING);
    assert_eq!(staging.len(), super::intake::ADD_STAGING.len() + 18);
    staging
}

/// Whether a held folder's path still names it, read with no link followed in its last
/// part. Input: the held folder. Output: true when the path's device and inode are the
/// held folder's.
#[cfg(unix)]
fn in_place(held: &Held) -> bool {
    let at_path = rustix::fs::statat(
        rustix::fs::CWD,
        &held.path,
        rustix::fs::AtFlags::SYMLINK_NOFOLLOW,
    );
    match (rustix::fs::fstat(&held.fd), at_path) {
        (Ok(fd), Ok(path)) => folder_id(&fd) == folder_id(&path),
        _ => false,
    }
}

/// Whether a held folder's path still names it on Windows, where a home move holds only
/// the path and each folder move opens it as itself: always. Input: the held folder.
/// Output: true.
#[cfg(windows)]
fn in_place(_: &Held) -> bool {
    true
}

/// Moves one folder between the held homes. Inputs: both homes, the name, the staging
/// prefix and the tally. Output: how it went, or the code.
#[cfg(unix)]
fn move_one(
    from: &Held,
    to: &Held,
    name: &str,
    staging: &str,
    tally: &Tally,
) -> Result<Went, EngineError> {
    use rustix::io::Errno;
    tally.go_on()?;
    #[cfg(test)]
    if SEAM.with(std::cell::Cell::get).is_some() {
        return copy_one(from, to, name, staging).map(|()| Went::Copied);
    }
    match rename_between(&from.fd, &to.fd, name) {
        Ok(()) => Ok(Went::Renamed),
        Err(Errno::XDEV | Errno::DEADLK) => {
            copy_one(from, to, name, staging).map(|()| Went::Copied)
        }
        Err(Errno::EXIST | Errno::NOTEMPTY) => Err(refused("home_destination_exists")),
        Err(errno) => Err(super::intake::failed_step(
            "rename",
            &std::io::Error::from(errno),
            "home_move_failed",
        )),
    }
}

/// Moves one folder between the held homes on Windows through the kernel's checked handle
/// move, which opens the folder and the new home as themselves and renames the handle with
/// no replace, so it never stages. Inputs: both homes, the name, the unused staging prefix
/// and the tally. Output: how it went, or the code.
#[cfg(windows)]
fn move_one(
    from: &Held,
    to: &Held,
    name: &str,
    _: &str,
    tally: &Tally,
) -> Result<Went, EngineError> {
    tally.go_on()?;
    checked_move(&to.path, &from.path.join(name), name).map(|()| Went::Renamed)
}

/// The kernel's checked handle move of one folder into `home` as `name`, its refusals as
/// home move codes. Inputs: the home, the folder and the name. Output: Ok, or the code.
#[cfg(windows)]
fn checked_move(home: &Path, folder: &Path, name: &str) -> Result<(), EngineError> {
    use kernel_storage::fs_home::move_dir::{MoveRefusal, move_into};
    move_into(home, folder, name).map_err(|refusal| {
        refused(match refusal {
            MoveRefusal::Scope => "fs_scope",
            MoveRefusal::Link => "fs_link",
            MoveRefusal::Owner => "fs_owner",
            MoveRefusal::Exists => "home_destination_exists",
            MoveRefusal::CrossVolume => "home_move_other_drive",
            MoveRefusal::Failed(_) => "home_move_failed",
        })
    })
}

/// Renames `name` from one held folder to the other, never replacing anything there.
/// Inputs: both folders and the name. Output: Ok, or the errno.
#[cfg(unix)]
fn rename_between(
    from: &std::os::fd::OwnedFd,
    to: &std::os::fd::OwnedFd,
    name: &str,
) -> Result<(), rustix::io::Errno> {
    rustix::fs::renameat_with(from, name, to, name, rustix::fs::RenameFlags::NOREPLACE)
}

/// Both held homes as trees a copy walks under. Inputs: both homes. Output: the trees, or
/// `home_move_failed`.
#[cfg(unix)]
fn trees(from: &Held, to: &Held) -> Result<(Tree, Tree), EngineError> {
    let tree =
        |held: &Held| Tree::held(&held.fd, &held.path).map_err(|_| refused("home_move_failed"));
    Ok((tree(from)?, tree(to)?))
}

/// Copies one folder into the held new home with the checked copy, every entry under the
/// held homes, and clears its source once the check matched; a source the clear could not
/// empty is made whole again. Inputs: both homes, the name and the staging prefix. Output:
/// Ok, or the code.
#[cfg(unix)]
fn copy_one(from: &Held, to: &Held, name: &str, staging: &str) -> Result<(), EngineError> {
    let (home, next) = trees(from, to)?;
    let name = std::ffi::OsStr::new(name);
    let source = Spot {
        folder: &home,
        name,
    };
    let landed = Spot {
        folder: &next,
        name,
    };
    match walk::move_by_copy(source, landed, staging) {
        Err(failure) if failure.0 == "home_move_source_left" => {
            Err(match walk::restore(landed, source) {
                Ok(()) => refused("home_move_failed"),
                Err(_) => refused("home_move_partial"),
            })
        }
        moved => moved,
    }
}

/// Puts one moved folder back in the old home. Inputs: both homes, the name, how it went
/// and the staging prefix. Output: Ok, or the code.
#[cfg(unix)]
fn put_back(
    from: &Held,
    to: &Held,
    name: &str,
    went: Went,
    staging: &str,
) -> Result<(), EngineError> {
    match went {
        Went::Renamed => {
            rename_between(&to.fd, &from.fd, name).map_err(|_| refused("home_move_partial"))
        }
        Went::Copied => {
            let (home, next) = trees(from, to)?;
            let name = std::ffi::OsStr::new(name);
            walk::move_by_copy(
                Spot {
                    folder: &next,
                    name,
                },
                Spot {
                    folder: &home,
                    name,
                },
                staging,
            )
        }
    }
}

/// Puts one moved folder back in the old home on Windows. Inputs: both homes, the name, how
/// it went and the unused staging prefix. Output: Ok, or the code.
#[cfg(windows)]
fn put_back(from: &Held, to: &Held, name: &str, went: Went, _: &str) -> Result<(), EngineError> {
    assert_eq!(went, Went::Renamed);
    checked_move(&from.path, &to.path.join(name), name)
}

/// Removes the staging folders a stopped copy of one home move left in a held new home:
/// only entries named by [`home_staging`] for that move's exchange that are real folders,
/// never through a link. Inputs: the held home and the exchange. Output: how many were
/// removed.
#[cfg(unix)]
pub(crate) fn sweep_target(to: &Held, exchange: u64) -> usize {
    let staging = home_staging(exchange);
    let copy_staging = |name: &str| name.starts_with(&staging);
    Tree::held(&to.fd, &to.path).map_or(0, |home| walk::sweep(&home, &copy_staging))
}

/// Sweeps the copy staging a settled home move left in its new home, once the settle's
/// transaction committed: the home is held with no link followed in any part and only
/// if this user owns it; an exchange below 0 sweeps nothing. Input: the settled move's new
/// home and exchange as stored, None when no move settled. Output: whether a move settled.
#[cfg(unix)]
pub(crate) fn settle_target(target: Option<(PathBuf, i64)>) -> bool {
    let Some((target, exchange)) = target else {
        return false;
    };
    let swept = hold(&target).map_or(0, |to| {
        u64::try_from(exchange).map_or(0, |exchange| sweep_target(&to, exchange))
    });
    eprintln!("home_move_settle_swept staging={swept}");
    true
}

/// Sweeps nothing on Windows, where a home move never copies. Input: the settled move's
/// new home and exchange as stored, None when no move settled. Output: whether a move
/// settled.
#[cfg(windows)]
pub(crate) fn settle_target(target: Option<(PathBuf, i64)>) -> bool {
    target.is_some()
}

#[cfg(test)]
mod tests;
