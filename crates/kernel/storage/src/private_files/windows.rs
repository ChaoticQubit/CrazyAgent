use std::fs::File;
use std::io::{self, ErrorKind, Write as _};
use std::path::Path;
use std::time::Duration;

use crazyagent_win_sandbox::{container_sid, private};

use super::below_home;
use crate::folder::Below;

/// The mode [`Below::make`] takes for a folder nobody but its owner has rights to.
const OWNERS_ONLY: u32 = 0o700;

/// How long a write into the home of a running agent waits for other agents that are starting or
/// ending.
const TURN_WAIT: Duration = Duration::from_secs(10);

/// The name of a file or folder in the folder it is in.
fn name_of(path: &Path) -> io::Result<&[u8]> {
    let name = path.file_name().and_then(|name| name.to_str());
    name.map(str::as_bytes)
        .ok_or(ErrorKind::InvalidInput.into())
}

/// The folder a file or folder is in, held open, on a disk that keeps rights.
fn folder_of(path: &Path) -> io::Result<Below> {
    let folder = Below::open(path.parent().ok_or(ErrorKind::InvalidInput)?)?;
    folder.may_change()?;
    Ok(folder)
}

/// Makes a folder and each one above it that is missing, all private from their first moment. One
/// that is there has to be private already. Input: its path.
///
/// # Errors
///
/// [`ErrorKind::PermissionDenied`] when somebody else has rights to the folder that is there,
/// [`ErrorKind::NotADirectory`] for a link, a junction or a file in its place,
/// [`ErrorKind::Unsupported`] with nothing made on a disk that is no local NTFS one, or the
/// disk's own.
pub fn make_folder(folder: &Path) -> io::Result<()> {
    let name = name_of(folder)?;
    let above = match folder_of(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            make_folder(folder.parent().ok_or(error)?)?;
            folder_of(folder)?
        }
        above => above?,
    };
    above.make(name, |_| Some(OWNERS_ONLY))?;
    let made = above.below(name)?.ok_or(ErrorKind::NotADirectory)?;
    made.check_private()
}

/// Makes the new private folder that is an agent's home. Input: its path, whose folder is there.
///
/// # Errors
///
/// [`ErrorKind::AlreadyExists`] for a taken path, [`ErrorKind::Unsupported`] on a disk that is no
/// local NTFS one, or the disk's own.
pub fn make_home(home: &Path) -> io::Result<()> {
    folder_of(home)?.make_home(name_of(home)?)
}

/// Opens a file to write to it, made private when there is none and judged before it is given.
fn writable(file: &Path, access: u32) -> io::Result<File> {
    let (name, folder) = (name_of(file)?, folder_of(file)?);
    match folder.create_private(name) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    let opened = folder.unlinked(name, access)?.ok_or(ErrorKind::NotFound)?;
    check(&opened)?;
    Ok(opened)
}

/// Opens a file to write at its end, made private when there is none. Input: its path.
///
/// # Errors
///
/// [`ErrorKind::PermissionDenied`] with nothing written for a file somebody else has rights to, a
/// link or a junction, [`ErrorKind::Unsupported`] on a disk that is no local NTFS one, or the
/// disk's own.
pub fn append(file: &Path) -> io::Result<File> {
    writable(file, Below::WRITE_AT_THE_END)
}

/// Opens a file with nothing left in it to write it anew, made private when there is none. A stop
/// before the write is done loses what it held; [`replace`] does not. Input: its path.
///
/// # Errors
///
/// As [`append`].
pub fn emptied(file: &Path) -> io::Result<File> {
    let opened = writable(file, Below::WRITE)?;
    opened.set_len(0)?;
    Ok(opened)
}

/// Puts a new private file in place of whatever file is at a path, in one step once it is whole
/// and on the disk, so that a stop at any moment leaves the old one or the new one. A file there
/// that others had rights to is private afterwards. Inputs: the path, the path beside it the new
/// one is written at, and what writes it.
///
/// # Errors
///
/// What the writing gave, [`ErrorKind::PermissionDenied`] for a link or junction at the path,
/// [`ErrorKind::Unsupported`] on a disk that is no local NTFS one, or the disk's own, with the old
/// file as it was.
pub fn replace(
    file: &Path,
    next: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    assert_eq!(file.parent(), next.parent(), "both are in one folder");
    let (name, next, folder) = (name_of(file)?, name_of(next)?, folder_of(file)?);
    drop(folder.unlinked(name, 0)?);
    let mut made = made_anew(&folder, next)?;
    write(&mut made)?;
    made.sync_all()?;
    drop(made);
    folder.replace(next, name)
}

/// Makes a new private file, in place of any file or link of that name.
fn made_anew(folder: &Below, name: &[u8]) -> io::Result<File> {
    match folder.remove_own(name) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    folder.create_private(name)
}

/// Writes a new private file in place of any file or link of that name, which is removed first
/// and never followed. Inputs: the path and the bytes.
///
/// # Errors
///
/// [`ErrorKind::Unsupported`] on a disk that is no local NTFS one, or the disk's own.
pub fn fresh(file: &Path, bytes: &[u8]) -> io::Result<()> {
    made_anew(&folder_of(file)?, name_of(file)?)?.write_all(bytes)
}

/// Makes a new empty private file, open to write. Input: its path, whose folder is there.
///
/// # Errors
///
/// [`ErrorKind::AlreadyExists`] for a taken path, a link included, [`ErrorKind::Unsupported`] on a
/// disk that is no local NTFS one, or the disk's own.
pub fn new_file(file: &Path) -> io::Result<File> {
    folder_of(file)?.create_private(name_of(file)?)
}

/// The path of a file below a home as [`Below`] takes one.
fn way_below(home: &Path, file: &Path) -> io::Result<String> {
    let parts: Option<Vec<&str>> = below_home(home, file)
        .iter()
        .map(|part| part.to_str())
        .collect();
    Ok(parts.ok_or(ErrorKind::InvalidInput)?.join("/"))
}

/// Writes a new file below the home of an agent that has not started, in place of any file or link
/// of that name, which is removed first and never followed. The file has exactly the list the home
/// passes on before a byte is in it, so the agent reads it once it has started, and nobody else
/// ever does. Inputs: the home, the file's path, whose folders are there, and the bytes.
///
/// # Errors
///
/// [`ErrorKind::PermissionDenied`] with nothing written when the home gives rights to anybody but
/// its owner, any agent's container included, or when a folder on the way has other rights than the
/// home's, [`ErrorKind::Unsupported`] on a disk that is no local NTFS one, or the disk's own.
///
/// # Panics
///
/// For a path that is not below the home by plain names alone.
pub fn fresh_in_home(home: &Path, file: &Path, bytes: &[u8]) -> io::Result<()> {
    written(home, &way_below(home, file)?, bytes, None)
}

/// The work of [`fresh_in_running_home`], while no start and no end of an agent changes the home's
/// list. Inputs: the home, the name of the agent's container, the file's path and the bytes.
pub(super) fn fresh_while_it_runs(
    home: &Path,
    container: &str,
    file: &Path,
    bytes: &[u8],
) -> io::Result<()> {
    let below = way_below(home, file)?;
    let agent = container_sid(container)
        .map_err(|error| io::Error::new(ErrorKind::InvalidInput, error.to_string()))?;
    private::between_changes(TURN_WAIT, || written(home, &below, bytes, Some(&agent)))
}

/// Writes a new file in a home. Inputs: the home, the way to the file, the bytes and the SID of the
/// container that may be on the home.
fn written(home: &Path, below: &str, bytes: &[u8], agent: Option<&[u8]>) -> io::Result<()> {
    let home = Below::open(home)?;
    home.may_change()?;
    home.check_home(agent)?;
    match home.remove_own(below.as_bytes()) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = home.create_in_home(below.as_bytes(), agent)?;
    file.write_all(bytes)
}

/// Makes a new empty file below the home of an agent that has not started, open to write, with the
/// rights [`fresh_in_home`] gives one. Inputs: the home and the file's path, whose folders are there.
///
/// # Errors
///
/// [`ErrorKind::AlreadyExists`] for a taken path, a link included, or as [`fresh_in_home`].
///
/// # Panics
///
/// For a path that is not below the home by plain names alone.
pub fn new_file_in_home(home: &Path, file: &Path) -> io::Result<File> {
    let below = way_below(home, file)?;
    let home = Below::open(home)?;
    home.may_change()?;
    home.create_in_home(below.as_bytes(), None)
}

/// Removes a file or link below an agent's home, whether the agent runs or not, never what a link leads
/// to. The home is held as the folder it is, so one that became a link or junction leads nowhere else.
/// Inputs: the home and the file's path.
///
/// # Errors
///
/// [`ErrorKind::NotFound`] when it is not there, [`ErrorKind::NotADirectory`] with nothing removed for
/// a link or junction in place of the home or of a folder on the way, [`ErrorKind::Unsupported`] on a
/// disk that is no local NTFS one, or the disk's own.
///
/// # Panics
///
/// For a path that is not below the home by plain names alone.
pub fn remove_in_home(home: &Path, file: &Path) -> io::Result<()> {
    let below = way_below(home, file)?;
    Below::open(home)?.remove_own(below.as_bytes())
}

/// Makes a folder below the home of an agent that has not started and each one on the way that is
/// missing, with the rights the home passes on, so that [`fresh_in_home`] can write in it. One that
/// is there stays as it is.
/// Inputs: the home and the folder's path.
///
/// # Errors
///
/// [`ErrorKind::PermissionDenied`] with nothing made when the home gives rights to anybody but its
/// owner, any agent's container included, [`ErrorKind::NotADirectory`] for a link, a junction or a file on
/// the way, [`ErrorKind::Unsupported`] on a disk that is no local NTFS one, or the disk's own.
///
/// # Panics
///
/// For a path that is not below the home by plain names alone.
pub fn make_folder_in_home(home: &Path, folder: &Path) -> io::Result<()> {
    let below = way_below(home, folder)?;
    let home = Below::open(home)?;
    home.may_change()?;
    home.check_home(None)?;
    home.make(below.as_bytes(), |_| None)
}

/// Opens a file of a private folder to read it. Input: its path.
///
/// # Errors
///
/// As [`unlinked`] and [`check`].
pub fn opened(file: &Path) -> io::Result<File> {
    let opened = unlinked(file)?;
    check(&opened)?;
    Ok(opened)
}

/// Opens a file to read it, never through a link. Whose it is gets judged by [`check`]. Input: its
/// path.
///
/// # Errors
///
/// [`ErrorKind::PermissionDenied`] for a link or a junction, [`ErrorKind::Unsupported`] on a disk
/// that is no local NTFS one, or the disk's own.
pub fn unlinked(file: &Path) -> io::Result<File> {
    let opened = folder_of(file)?.unlinked(name_of(file)?, Below::READ)?;
    opened.ok_or(ErrorKind::NotFound.into())
}

/// Refuses an open file that is no plain one, has a second name, is another account's or is one
/// somebody else has a right to. Input: the file.
///
/// # Errors
///
/// [`ErrorKind::PermissionDenied`] with the reason for such a file, or the disk's own.
pub fn check(file: &File) -> io::Result<()> {
    if file.metadata()?.is_dir() {
        let why = "a private file is a folder";
        return Err(io::Error::new(ErrorKind::PermissionDenied, why));
    }
    private::check(file)
}

/// Writes to the disk which files a folder has, after one was made, renamed or removed. Input: its
/// path.
///
/// # Errors
///
/// The disk's own.
pub fn sync_folder(folder: &Path) -> io::Result<()> {
    private::sync_folder(folder)
}
