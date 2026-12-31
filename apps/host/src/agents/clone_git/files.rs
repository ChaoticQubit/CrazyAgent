use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;
use rustix::path::Arg;

use super::{UNSAFE, in_time};

const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const READ: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);
const NEW: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// The most bytes of a file whose text is looked at.
const TEXT_BYTES_MAX: u64 = 64 << 20;

/// The most bytes of an index, a message or a log that is kept.
pub(super) const KEPT_BYTES_MAX: u64 = 256 << 20;

/// The most bytes copied before the time is asked again.
pub(super) const PIECE_BYTES: usize = 1 << 20;

/// What an entry of a folder is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Folder,
    File,
    Other,
}

pub(in crate::agents) fn folder(path: &Path) -> Result<OwnedFd, &'static str> {
    rustix::fs::open(path, FOLDER, Mode::empty()).map_err(|_| UNSAFE)
}

/// The folder `name` in `at`, or none when nothing is there. A link is a refusal.
pub(in crate::agents) fn inside(
    at: BorrowedFd<'_>,
    name: impl Arg,
) -> Result<Option<OwnedFd>, &'static str> {
    match rustix::fs::openat(at, name, FOLDER, Mode::empty()) {
        Ok(found) => Ok(Some(found)),
        Err(Errno::NOENT) => Ok(None),
        Err(_) => Err(UNSAFE),
    }
}

/// The folder at the end of `parts` below `top`, which must be there.
pub(in crate::agents) fn below(
    top: BorrowedFd<'_>,
    parts: &[&str],
) -> Result<OwnedFd, &'static str> {
    let mut at = top.try_clone_to_owned().map_err(|_| UNSAFE)?;
    for part in parts {
        at = inside(at.as_fd(), *part)?.ok_or(UNSAFE)?;
    }
    Ok(at)
}

/// A new folder `name` in `at`, never one that is there.
pub(in crate::agents) fn made(
    at: BorrowedFd<'_>,
    name: impl Arg + Copy,
) -> Result<OwnedFd, &'static str> {
    rustix::fs::mkdirat(at, name, Mode::from_raw_mode(0o755)).map_err(|_| UNSAFE)?;
    inside(at, name)?.ok_or(UNSAFE)
}

pub(super) fn exists(at: BorrowedFd<'_>, name: impl Arg) -> bool {
    !matches!(
        rustix::fs::statat(at, name, AtFlags::SYMLINK_NOFOLLOW),
        Err(Errno::NOENT)
    )
}

/// Every entry of a folder but itself and its parent, with what each is.
pub(super) fn entries(at: BorrowedFd<'_>) -> Result<Vec<(CString, Kind)>, &'static str> {
    let mut found = Vec::new();
    for entry in Dir::read_from(at).map_err(|_| UNSAFE)? {
        let entry = entry.map_err(|_| UNSAFE)?;
        let name = entry.file_name();
        if name == c"." || name == c".." {
            continue;
        }
        let kind = match entry.file_type() {
            FileType::Unknown => rustix::fs::statat(at, name, AtFlags::SYMLINK_NOFOLLOW)
                .map(|stat| FileType::from_raw_mode(stat.st_mode))
                .map_err(|_| UNSAFE)?,
            kind => kind,
        };
        let kind = match kind {
            FileType::Directory => Kind::Folder,
            FileType::RegularFile => Kind::File,
            _ => Kind::Other,
        };
        found.push((name.to_owned(), kind));
    }
    Ok(found)
}

/// The plain file `name` in `at`, open to read, or none when nothing is there. Anything else
/// is a refusal, and a pipe does not block.
fn plain(at: BorrowedFd<'_>, name: &CStr) -> Result<Option<File>, &'static str> {
    let file = match rustix::fs::openat(at, name, READ, Mode::empty()) {
        Ok(found) => File::from(found),
        Err(Errno::NOENT) => return Ok(None),
        Err(_) => return Err(UNSAFE),
    };
    file.metadata()
        .is_ok_and(|found| found.is_file())
        .then_some(Some(file))
        .ok_or(UNSAFE)
}

/// The bytes of the plain file `name` in `at`, or none when nothing is there.
pub(in crate::agents) fn read(
    at: BorrowedFd<'_>,
    name: &CStr,
) -> Result<Option<Vec<u8>>, &'static str> {
    let Some(file) = plain(at, name)? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take(TEXT_BYTES_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNSAFE)?;
    (bytes.len() as u64 <= TEXT_BYTES_MAX)
        .then_some(Some(bytes))
        .ok_or(UNSAFE)
}

fn new(at: BorrowedFd<'_>, name: impl Arg) -> Result<File, &'static str> {
    rustix::fs::openat(at, name, NEW, Mode::from_raw_mode(0o644))
        .map(File::from)
        .map_err(|_| UNSAFE)
}

/// What was done to keep a new git folder over a stop of the computer, in order.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// The file or folder with this number was written out.
    Settled(u64),
    /// The new git folder took the place of the old one.
    Exchanged,
}

#[cfg(test)]
thread_local! {
    pub(super) static STEPS: std::cell::RefCell<Vec<Step>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Writes out an open file, or the names in an open folder.
pub(super) fn settled(at: impl AsFd) -> Result<(), &'static str> {
    #[cfg(test)]
    {
        let number = rustix::fs::fstat(&at).map_err(|_| UNSAFE)?.st_ino;
        STEPS.with_borrow_mut(|steps| steps.push(Step::Settled(number)));
    }
    rustix::fs::fsync(at).map_err(|_| UNSAFE)
}

/// Writes out the names in a folder the host made and in every folder below it, each after
/// those below it.
pub(super) fn settled_below(at: BorrowedFd<'_>) -> Result<(), &'static str> {
    for (name, kind) in entries(at)? {
        if kind == Kind::Folder {
            settled_below(inside(at, name.as_c_str())?.ok_or(UNSAFE)?.as_fd())?;
        }
    }
    settled(at)
}

/// Has the disk keep everything written out before, past its own cache.
pub(super) fn kept(at: BorrowedFd<'_>) -> Result<(), &'static str> {
    at.try_clone_to_owned()
        .and_then(|at| File::from(at).sync_all())
        .map_err(|_| UNSAFE)
}

/// Writes a new file, never over or through an entry that is there.
pub(in crate::agents) fn write(
    at: BorrowedFd<'_>,
    name: impl Arg,
    bytes: &[u8],
) -> Result<(), &'static str> {
    let mut file = new(at, name)?;
    file.write_all(bytes).map_err(|_| UNSAFE)?;
    settled(&file)
}

/// Copies the bytes of a plain file, when there is one, into a new one of the same name, in pieces.
/// Inputs: the folders, the name and whether the time for the work is over, asked for each piece.
pub(super) fn copy(
    from: BorrowedFd<'_>,
    to: BorrowedFd<'_>,
    name: &CStr,
    over: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    let Some(mut file) = plain(from, name)? else {
        return Ok(());
    };
    let mut made = new(to, name)?;
    let mut piece = vec![0; PIECE_BYTES];
    loop {
        in_time(over)?;
        match file.read(&mut piece) {
            Ok(0) => return settled(&made),
            Ok(read) => made.write_all(&piece[..read]).map_err(|_| UNSAFE)?,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(UNSAFE),
        }
    }
}

/// [`copy`] for a file that no work makes larger than [`KEPT_BYTES_MAX`], refused above that.
pub(super) fn copy_small(
    from: BorrowedFd<'_>,
    to: BorrowedFd<'_>,
    name: &CStr,
    over: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    let size = plain(from, name)?.map(|file| file.metadata().map(|found| found.len()));
    let size = size.transpose().map_err(|_| UNSAFE)?.unwrap_or_default();
    if size > KEPT_BYTES_MAX {
        eprintln!("{UNSAFE} a file of {size} bytes in the git folder");
        return Err(UNSAFE);
    }
    copy(from, to, name, over)
}

/// Whether two open folders are one.
pub(super) fn same(one: BorrowedFd<'_>, other: BorrowedFd<'_>) -> bool {
    let id = |at| rustix::fs::fstat(at).map(|stat| (stat.st_dev, stat.st_ino));
    matches!((id(one), id(other)), (Ok(one), Ok(other)) if one == other)
}
