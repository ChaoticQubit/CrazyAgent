use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use kernel_storage::folder::{Below, Stood};
use serde::{Deserialize, Serialize};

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

/// Whether something was written, made or moved into a folder after what is in it was decided on, yes
/// where that cannot be told. The folder's own time says nothing, and neither does what its owner
/// may not look into, since nobody could write there. Inputs: the folder and the moments.
pub(super) fn written(top: &Path, since: Since) -> bool {
    let Ok(copy) = Below::open(top) else {
        return true;
    };
    let mut folders = vec![Vec::new()];
    let mut left = LOOKED_AT_MAX;
    while let Some(folder) = folders.pop() {
        let below = match copy.below(&folder) {
            Ok(Some(below)) => below,
            Ok(None) => continue,
            Err(error) if error.kind() == ErrorKind::PermissionDenied => continue,
            Err(_) => return true,
        };
        let names = match below.names(b"") {
            Err(error) if error.kind() == ErrorKind::PermissionDenied => continue,
            Ok(names) if names.len() <= left => names,
            _ => return true,
        };
        left -= names.len();
        for (name, _) in names {
            let looked = below
                .stood(&name)
                .and_then(|stood| Ok((stood, below.changed_ms(&name)?)));
            let (stood, at) = match looked {
                Err(error) if error.kind() == ErrorKind::PermissionDenied => continue,
                Err(_) => return true,
                Ok(looked) => looked,
            };
            let is_folder = matches!(stood, Stood::Folder(_));
            if !is_folder && at > since.files || at > since.folders {
                return true;
            }
            if is_folder {
                let path = match folder.is_empty() {
                    true => name,
                    false => [&folder[..], b"/", &name].concat(),
                };
                if at > since.files && moved(&top.join(OsStr::from_bytes(&path))) {
                    return true;
                }
                folders.push(path);
            }
        }
    }
    false
}
