use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::Path;

use rustix::fs::OFlags;

use super::below_home;

fn writing() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.mode(0o600);
    options
}

/// Makes a folder and each one above it that is missing, all private. One that is there stays as
/// it is. Input: its path.
///
/// # Errors
///
/// The disk's own.
pub fn make_folder(folder: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(folder)
}

/// Makes the new private folder that is an agent's home. Input: its path, whose folder is there.
///
/// # Errors
///
/// [`ErrorKind::AlreadyExists`] for a taken path, or the disk's own.
pub fn make_home(home: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(home)
}

/// Makes a folder below an agent's home and each one on the way that is missing, all private. One
/// that is there stays as it is. Inputs: the home and the folder's path.
///
/// # Errors
///
/// The disk's own.
///
/// # Panics
///
/// For a path that is not below the home by plain names alone.
pub fn make_folder_in_home(home: &Path, folder: &Path) -> io::Result<()> {
    make_folder(&home.join(below_home(home, folder)))
}

/// Opens a file to write at its end, made private when there is none. Input: its path.
///
/// # Errors
///
/// The disk's own.
pub fn append(file: &Path) -> io::Result<File> {
    writing().create(true).append(true).open(file)
}

/// Opens a file with nothing left in it to write it anew, made private when there is none. A stop
/// before the write is done loses what it held; [`replace`] does not. Input: its path.
///
/// # Errors
///
/// The disk's own.
pub fn emptied(file: &Path) -> io::Result<File> {
    writing().create(true).write(true).truncate(true).open(file)
}

/// Puts a new private file in place of whatever file is at a path, in one step once it is whole
/// and on the disk, so that a stop at any moment leaves the old one or the new one. Inputs: the
/// path, the path beside it the new one is written at, and what writes it.
///
/// # Errors
///
/// What the writing gave, or the disk's own, with the old file as it was.
pub fn replace(
    file: &Path,
    next: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let mut made = emptied(next)?;
    write(&mut made)?;
    made.sync_all()?;
    fs::rename(next, file)
}

/// Writes a new private file in place of any file or link of that name, which is removed first
/// and never followed. Inputs: the path and the bytes.
///
/// # Errors
///
/// The disk's own.
pub fn fresh(file: &Path, bytes: &[u8]) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    new_file(file)?.write_all(bytes)
}

/// Makes a new empty private file, open to write. Input: its path, whose folder is there.
///
/// # Errors
///
/// [`ErrorKind::AlreadyExists`] for a taken path, a link included, or the disk's own.
pub fn new_file(file: &Path) -> io::Result<File> {
    writing().create_new(true).write(true).open(file)
}

/// Makes a new empty file below an agent's home as [`new_file`] does. Inputs: the home and the
/// file's path.
///
/// # Errors
///
/// As [`new_file`].
///
/// # Panics
///
/// For a path that is not below the home by plain names alone.
pub fn new_file_in_home(home: &Path, file: &Path) -> io::Result<File> {
    new_file(&home.join(below_home(home, file)))
}

/// Writes a new private file below an agent's home as [`fresh`] does. Inputs: the home, the file's
/// path and the bytes.
///
/// # Errors
///
/// The disk's own.
///
/// # Panics
///
/// For a path that is not below the home by plain names alone.
pub fn fresh_in_home(home: &Path, file: &Path, bytes: &[u8]) -> io::Result<()> {
    fresh(&home.join(below_home(home, file)), bytes)
}

/// Removes a file or link below an agent's home, never what a link in its place leads to. Inputs: the
/// home and the file's path.
///
/// # Errors
///
/// The disk's own.
///
/// # Panics
///
/// For a path that is not below the home by plain names alone.
pub fn remove_in_home(home: &Path, file: &Path) -> io::Result<()> {
    fs::remove_file(home.join(below_home(home, file)))
}

/// Opens a file of a private folder to read it. Input: its path.
///
/// # Errors
///
/// The disk's own.
pub fn opened(file: &Path) -> io::Result<File> {
    File::open(file)
}

/// Opens a file to read it, never through a link and never waiting for the other end of a pipe.
/// What it is gets judged by [`check`]. Input: its path.
///
/// # Errors
///
/// For a link, or the disk's own.
pub fn unlinked(file: &Path) -> io::Result<File> {
    let flags = OFlags::NOFOLLOW.union(OFlags::NONBLOCK).bits();
    OpenOptions::new()
        .read(true)
        .custom_flags(flags.cast_signed())
        .open(file)
}

/// Refuses an open file that is no plain one, has a second name or is another user's. Its mode is
/// not looked at. Input: the file.
///
/// # Errors
///
/// [`ErrorKind::PermissionDenied`] for such a file, or the disk's own.
pub fn check(file: &File) -> io::Result<()> {
    let found = file.metadata()?;
    let ours = found.uid() == rustix::process::geteuid().as_raw();
    if found.is_file() && found.nlink() == 1 && ours {
        return Ok(());
    }
    Err(ErrorKind::PermissionDenied.into())
}

/// Writes to the disk which files a folder has, after one was made, renamed or removed. Input: its
/// path.
///
/// # Errors
///
/// The disk's own.
pub fn sync_folder(folder: &Path) -> io::Result<()> {
    File::open(folder)?.sync_all()
}
