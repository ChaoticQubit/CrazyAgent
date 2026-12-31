use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::time::{Duration, Instant};

use kernel_storage::folder::{Below, Stood};
use serde::{Deserialize, Serialize};

use super::super::now_ms;

/// The most entries of a folder that are looked at.
const LOOKED_AT_MAX: usize = 1 << 24;

/// The moments, in milliseconds since the epoch, up to which what is in a folder was decided on. The
/// one of the folders in it is later where the host itself takes files out of them after the other.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub(in super::super) struct Since {
    pub(in super::super) files: u64,
    pub(in super::super) folders: u64,
}

impl Since {
    /// One moment for everything.
    pub(in super::super) fn moment(at: u64) -> Self {
        Self {
            files: at,
            folders: at,
        }
    }
}

/// Whether a folder was last changed by its own move or its rights, which leave the time its content
/// changed as it was, and not by what was put in or taken out, which sets both. Yes where that cannot
/// be told. Input: the folder.
fn moved(folder: &Path) -> bool {
    fs::symlink_metadata(folder).map_or(true, |found| {
        (found.ctime(), found.ctime_nsec()) != (found.mtime(), found.mtime_nsec())
    })
}

/// The most folders a look holds open, one in the other. What lies below them is opened again from
/// the top once they are closed.
const HELD_MAX: usize = 64;

/// A look through a folder for what came after it was decided on.
struct Look<'a> {
    top: &'a Path,
    since: Since,
    over: &'a dyn Fn() -> bool,
    left_out: &'a dyn Fn(&[u8], bool) -> bool,
    left: usize,
}

impl Look<'_> {
    /// Looks at what one folder holds. Inputs: the folder, open, and its path below the top.
    /// Output: the folders in it, or none where something is new or cannot be told.
    fn through(&mut self, folder: &Below, path: &[u8]) -> Option<Vec<Vec<u8>>> {
        let names = match folder.names(b"") {
            Err(error) if error.kind() == ErrorKind::PermissionDenied => return Some(Vec::new()),
            Ok(names) if names.len() <= self.left => names,
            _ => return None,
        };
        self.left -= names.len();
        let mut folders = Vec::new();
        for (name, _) in names {
            if (self.over)() {
                return None;
            }
            let looked = folder
                .stood(&name)
                .and_then(|stood| Ok((stood, folder.changed_ms(&name)?)));
            let (stood, at) = match looked {
                Err(error) if error.kind() == ErrorKind::PermissionDenied => continue,
                Err(_) => return None,
                Ok(looked) => looked,
            };
            let is_folder = matches!(stood, Stood::Folder(_));
            if (self.left_out)(&joined(path, &name), is_folder) {
                continue;
            }
            if !is_folder && at > self.since.files || at > self.since.folders {
                return None;
            }
            if is_folder {
                let place = || self.top.join(OsStr::from_bytes(&joined(path, &name)));
                if at > self.since.files && moved(&place()) {
                    return None;
                }
                folders.push(name);
            }
        }
        Some(folders)
    }
}

/// The path of an entry of the folder at `path`, which is empty for the top.
fn joined(path: &[u8], name: &[u8]) -> Vec<u8> {
    match path.is_empty() {
        true => name.to_vec(),
        false => [path, b"/", name].concat(),
    }
}

/// Whether something was written, made or moved into a folder after what is in it was decided on, yes
/// where that cannot be told: also with the clock now before those moments, and when the look is not
/// over in time. The folder's own time says nothing, and neither does what its owner may not look
/// into, since nobody could write there. Inputs: the folder, the moments and the longest the look
/// takes.
pub(super) fn written(top: &Path, since: Since, within: Duration) -> bool {
    let until = Instant::now() + within;
    written_beside(top, since, &|| Instant::now() >= until, &|_, _| false)
}

/// [`written`] beside what does not count. Inputs: the folder, the moments, whether the time is over
/// and whether something does not count, asked with its path below the folder and whether it is a
/// folder, into which the look then does not go.
pub(in super::super) fn written_beside(
    top: &Path,
    since: Since,
    over: &dyn Fn() -> bool,
    left_out: &dyn Fn(&[u8], bool) -> bool,
) -> bool {
    let Ok(copy) = Below::open(top) else {
        return true;
    };
    if now_ms() < since.files.max(since.folders) {
        return true;
    }
    let mut look = Look {
        top,
        since,
        over,
        left_out,
        left: LOOKED_AT_MAX,
    };
    let mut later = vec![Vec::new()];
    while let Some(path) = later.pop() {
        let mut next = match copy.below(&path) {
            Ok(found) => found.map(|folder| (folder, path)),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => None,
            Err(_) => return true,
        };
        let mut held: Vec<(Below, Vec<u8>, Vec<Vec<u8>>)> = Vec::new();
        loop {
            if let Some((folder, path)) = next.take() {
                let Some(folders) = look.through(&folder, &path) else {
                    return true;
                };
                held.push((folder, path, folders));
            }
            let depth = held.len();
            let Some((folder, path, folders)) = held.last_mut() else {
                break;
            };
            let Some(name) = folders.pop() else {
                held.pop();
                continue;
            };
            let below = joined(path, &name);
            if depth == HELD_MAX {
                later.push(below);
                continue;
            }
            next = match folder.below(&name) {
                Ok(found) => found.map(|folder| (folder, below)),
                Err(error) if error.kind() == ErrorKind::PermissionDenied => None,
                Err(_) => return true,
            };
        }
    }
    false
}
