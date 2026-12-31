use super::{Command, Path, PathBuf, io};
use crazyagent_win_sandbox::private;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::sync::atomic::{AtomicU32, Ordering};

const DELETE: u32 = 0x0001_0000;
const FILE_LIST_DIRECTORY: u32 = 0x1;
const FILE_SHARE_READ: u32 = 0x1;
const FILE_SHARE_WRITE: u32 = 0x2;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// How many entries this process put into held folders, which numbers the next one.
static ENTRIES: AtomicU32 = AtomicU32::new(0);

/// The most taken names one hold passes over before it is refused.
const ENTRY_TRIES: usize = 64;

/// A checked working folder that nothing can rename, delete, replace or turn into a junction,
/// nor any folder above it, for as long as this is kept. Only [`hold`] makes one. One entry in
/// the folder is held too, as Windows makes a junction only of an empty folder.
#[derive(Debug)]
pub struct Held {
    _inside: File,
    _folder: File,
    path: PathBuf,
}

/// Opens an absolute folder to hold it, refusing a link or junction as its last component and a
/// folder whose drive path, the one a child starts by, leads elsewhere once it is held, as a
/// name ending in a dot or a space does. The folder's `.git` is held with it; a folder without
/// one gets an empty folder of its own for as long as the hold is kept. Input: the folder as the
/// caller checked it, every link followed. Output: the hold, or the error, `Unsupported` for a
/// folder on no drive letter, also for a folder without `.git` that takes no new entry.
pub fn hold(real: &Path) -> io::Result<Held> {
    if !real.is_absolute() {
        return Err(io::Error::other("cwd_hold_not_absolute"));
    }
    let folder = kept(real, FILE_LIST_DIRECTORY, 0)?;
    let path = on_drive(real).ok_or(io::ErrorKind::Unsupported)?;
    in_place(&folder, &path)?;
    let inside = match entry(&path, ".git", FILE_LIST_DIRECTORY, 0) {
        Ok(git) => git,
        Err(_) => own_entry(&path)?,
    };
    in_place(&folder, &path)?;
    Ok(Held {
        _inside: inside,
        _folder: folder,
        path,
    })
}

/// Opens a file or folder as itself, so that nothing can rename or delete it while the handle is
/// open. Inputs: its path, the access and any further flags. Output: the handle, or the error.
fn kept(path: &Path, access: u32, flags: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | flags)
        .open(path)
}

/// Checks that an open folder is a plain folder and that its drive path leads to itself.
/// Inputs: the folder and its drive path. Output: none, or the error.
fn in_place(folder: &File, path: &Path) -> io::Result<()> {
    let found = folder.metadata()?;
    let link = found.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    if link || !found.is_dir() || on_drive(&std::fs::canonicalize(path)?).as_deref() != Some(path) {
        return Err(io::Error::other("cwd_hold_moved"));
    }
    Ok(())
}

/// Holds one entry of a folder, whose own place, read from its handle, must be that folder.
/// Inputs: the folder's drive path, the name, the access and any further flags. Output: the
/// handle, or the error.
fn entry(folder: &Path, name: &str, access: u32, flags: u32) -> io::Result<File> {
    let entry = kept(&folder.join(name), access, flags)?;
    let place = PathBuf::from(OsString::from_wide(&private::place(&entry)?));
    if on_drive(&place).as_deref().and_then(Path::parent) != Some(folder) {
        return Err(io::Error::other("cwd_hold_moved"));
    }
    Ok(entry)
}

/// Makes and holds an empty folder in a folder; it goes when its handle closes, also when this
/// process is ended. Input: the folder's drive path. Output: the handle, or the error.
fn own_entry(folder: &Path) -> io::Result<File> {
    let mut made = Err(io::ErrorKind::AlreadyExists.into());
    for _ in 0..ENTRY_TRIES {
        let count = ENTRIES.fetch_add(1, Ordering::Relaxed);
        let name = format!(".crazyagent-hold-{}-{count}", std::process::id());
        made = std::fs::create_dir(folder.join(&name)).map(|()| name);
        if !matches!(&made, Err(taken) if taken.kind() == io::ErrorKind::AlreadyExists) {
            break;
        }
    }
    let name = made?;
    let access = FILE_LIST_DIRECTORY | DELETE;
    entry(folder, &name, access, FILE_FLAG_DELETE_ON_CLOSE).inspect_err(|_| {
        let _ = std::fs::remove_dir(folder.join(&name));
    })
}

/// Makes the command's child start in the held folder, by the path that names it while the hold
/// is kept. Inputs: the command and the hold, which must outlive the start. Output: the command.
pub fn apply(mut command: Command, held: &Held) -> Command {
    command.current_dir(&held.path);
    command
}

/// A drive path without the prefix a resolved one has. Input: an absolute path. Output: the
/// path, or none for one on no drive letter.
fn on_drive(path: &Path) -> Option<PathBuf> {
    let text = path.to_str()?;
    let plain = text.strip_prefix(r"\\?\").unwrap_or(text);
    (plain.as_bytes().get(1) == Some(&b':')).then(|| PathBuf::from(plain))
}

#[cfg(test)]
mod tests;
