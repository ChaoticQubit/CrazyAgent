use super::{Command, Path, PathBuf, io};
use std::fs::{File, OpenOptions};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};

const FILE_LIST_DIRECTORY: u32 = 0x1;
const FILE_SHARE_READ: u32 = 0x1;
const FILE_SHARE_WRITE: u32 = 0x2;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// A checked working folder that nothing can rename, delete or replace, nor any folder above
/// it, for as long as this is kept. Only [`hold`] makes one.
#[derive(Debug)]
pub struct Held {
    _folder: File,
    path: PathBuf,
}

/// Opens an absolute folder to hold it, refusing a link or junction as its last component and a
/// folder whose drive path, the one a child starts by, leads elsewhere once it is held, as a
/// name ending in a dot or a space does. Input: the folder as the caller
/// checked it, every link followed. Output: the hold, or the error, `Unsupported` for a folder
/// on no drive letter.
pub fn hold(real: &Path) -> io::Result<Held> {
    if !real.is_absolute() {
        return Err(io::Error::other("cwd_hold_not_absolute"));
    }
    let folder = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(real)?;
    let found = folder.metadata()?;
    let link = found.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    let path = on_drive(real).ok_or(io::ErrorKind::Unsupported)?;
    if link || !found.is_dir() || on_drive(&std::fs::canonicalize(&path)?).as_ref() != Some(&path) {
        return Err(io::Error::other("cwd_hold_moved"));
    }
    Ok(Held {
        _folder: folder,
        path,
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
