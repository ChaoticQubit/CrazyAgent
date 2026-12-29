//! Folders and files of a copy an agent could write, reached from the unconfined host one
//! open folder at a time, so no step follows a link.

use std::ffi::CStr;
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;

use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::path::Arg;

use super::UNSAFE;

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

fn settled(file: &File) -> Result<(), &'static str> {
    rustix::fs::fsync(file).map_err(|_| UNSAFE)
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
