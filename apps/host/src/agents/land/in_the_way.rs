use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use landing::Verb;
use landing::check::STAGED_PATHS_MAX;
use landing::diff::{Status, raw};

use super::super::git::{FAILED, Git};

const IN_THE_WAY: &str = "agents_your_files_in_the_way";

/// The most files looked through in a folder a change turns into a file.
const FOLDER_FILES_MAX: usize = 4_096;

/// The mode of a submodule, whose folder a switch of files leaves as it is.
const SUBMODULE: u32 = 0o160_000;

/// Where the paths git tracks before a switch of files are read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tracked {
    /// The index of the project's own checkout, which the owner may have changed.
    OwnersIndex,
    /// The tree the switch starts from, for a copy whose index was just made from it.
    FromTree,
}

/// One thing on disk the switch would write over or remove.
struct Found {
    path: Vec<u8>,
    /// Whether it stands where the change needs a folder.
    parent: bool,
}

/// Refuses a switch of the files under `root` from `from` to `to` that would write over
/// anything git does not track, ignored files included. Inputs: the git, the folder whose
/// files change, the two trees and where tracked paths are read. Output: nothing, or
/// `agents_your_files_in_the_way`, with nothing written.
pub(super) fn clear(
    git: &Git<'_>,
    root: &Path,
    from: &str,
    to: &str,
    tracked: Tracked,
) -> Result<(), &'static str> {
    let listing = |from: &str, to: &str| {
        git.output(&Verb::ChangedTree {
            from: from.to_owned(),
            to: to.to_owned(),
        })
    };
    let forward = listing(from, to)?;
    let backward = listing(to, from)?;
    let writes = raw(&forward)?;
    let back = raw(&backward)?;
    let mut found = Vec::new();
    for change in &writes {
        on_disk(root, change.path, change.new_mode, &mut found)?;
    }
    if found.is_empty() {
        return Ok(());
    }
    let text = |path: &[u8]| String::from_utf8(path.to_vec()).ok();
    let removed: Vec<String> = back
        .iter()
        .filter(|change| change.status == Status::Added)
        .filter_map(|change| text(change.path))
        .collect();
    let mut asked = BTreeSet::new();
    let mut aliases = Vec::with_capacity(found.len());
    for item in &found {
        let path = text(&item.path).ok_or(IN_THE_WAY)?;
        let lower = path.to_lowercase();
        let alias: Vec<&String> = removed
            .iter()
            .filter(|other| other.to_lowercase() == lower && same_file(root, &path, other))
            .collect();
        asked.extend(alias.iter().map(|other| (*other).clone()));
        asked.insert(path.clone());
        aliases.push((path, alias));
    }
    let held = match tracked {
        Tracked::OwnersIndex => indexed(git, asked)?,
        Tracked::FromTree => writes
            .iter()
            .filter(|change| change.status != Status::Added)
            .filter_map(|change| text(change.path))
            .chain(removed.iter().cloned())
            .collect(),
    };
    for (item, (path, alias)) in found.iter().zip(&aliases) {
        let exact = held.contains(path) && (!item.parent || removed.contains(path));
        if !exact && !alias.iter().any(|other| held.contains(*other)) {
            return Err(IN_THE_WAY);
        }
    }
    Ok(())
}

/// Adds what is on disk where a changed path goes: the first part of it that is not a
/// folder, else the path itself, or every file of the folder that is there.
fn on_disk(
    root: &Path,
    path: &[u8],
    mode: u32,
    found: &mut Vec<Found>,
) -> Result<(), &'static str> {
    let ends = path
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'/')
        .map(|(at, _)| at)
        .chain([path.len()]);
    for end in ends {
        let part = &path[..end];
        let meta = match fs::symlink_metadata(root.join(OsStr::from_bytes(part))) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(IN_THE_WAY),
        };
        let whole = end == path.len();
        if !meta.is_dir() {
            found.push(Found {
                path: part.to_vec(),
                parent: !whole,
            });
            return Ok(());
        }
        if whole && mode != SUBMODULE {
            folder_files(root, part, found)?;
        }
    }
    Ok(())
}

/// Adds every entry under a folder that is not itself a folder, links not followed.
fn folder_files(root: &Path, folder: &[u8], found: &mut Vec<Found>) -> Result<(), &'static str> {
    let mut folders = vec![folder.to_vec()];
    let mut seen = 0;
    while let Some(folder) = folders.pop() {
        let entries =
            fs::read_dir(root.join(OsStr::from_bytes(&folder))).map_err(|_| IN_THE_WAY)?;
        for entry in entries {
            let entry = entry.map_err(|_| IN_THE_WAY)?;
            seen += 1;
            if seen > FOLDER_FILES_MAX {
                return Err(IN_THE_WAY);
            }
            let mut path = folder.clone();
            path.push(b'/');
            path.extend_from_slice(entry.file_name().as_bytes());
            if entry.file_type().map_err(|_| IN_THE_WAY)?.is_dir() {
                folders.push(path);
            } else {
                found.push(Found {
                    path,
                    parent: false,
                });
            }
        }
    }
    Ok(())
}

/// Whether two relative paths name one file, as two letter cases do on some disks.
fn same_file(root: &Path, one: &str, other: &str) -> bool {
    let id = |path: &str| {
        fs::symlink_metadata(root.join(path))
            .ok()
            .map(|meta| (meta.dev(), meta.ino()))
    };
    id(one).is_some_and(|found| id(other) == Some(found))
}

/// Those of `asked` that the index of the folder git runs in holds, by their exact names.
fn indexed(git: &Git<'_>, asked: BTreeSet<String>) -> Result<BTreeSet<String>, &'static str> {
    let asked: Vec<String> = asked.into_iter().collect();
    let mut held = BTreeSet::new();
    for paths in asked.chunks(STAGED_PATHS_MAX) {
        let out = git.output(&Verb::StagedEntries {
            paths: paths.to_vec(),
        })?;
        for entry in out
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty())
        {
            let tab = entry.iter().position(|byte| *byte == b'\t').ok_or(FAILED)?;
            held.insert(String::from_utf8_lossy(&entry[tab + 1..]).into_owned());
        }
    }
    Ok(held)
}
