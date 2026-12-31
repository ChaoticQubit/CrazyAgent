use std::collections::BTreeSet;
use std::path::Path;

use landing::Verb;
use landing::check::STAGED_PATHS_MAX;
use landing::diff::{RawChange, Status, raw};

use super::super::git::{FAILED, Git};
use kernel_storage::folder::{Below, Stood, folders_of};

pub(super) const IN_THE_WAY: &str = "agents_your_files_in_the_way";

/// The most files looked through in a folder a change turns into a file.
const FOLDER_FILES_MAX: usize = 4_096;

/// The mode of a submodule, whose folder a switch of files leaves as it is.
pub(super) const SUBMODULE: u32 = 0o160_000;

/// Where the paths git tracks before a switch of files are read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tracked<'a> {
    /// The index of the project's own checkout, which the owner may have changed from the
    /// commit the switch starts from, named here.
    OwnersIndex(&'a str),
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
    tracked: Tracked<'_>,
) -> Result<(), &'static str> {
    let listed = git.changed(from, to, false)?;
    clear_of(git, root, &raw(&listed)?, tracked)
}

/// [`clear`] for a switch whose raw records, read without renames, are at hand. Inputs:
/// the git, the folder whose files change, the records and where tracked paths are read.
/// Output: as [`clear`].
pub(super) fn clear_of(
    git: &Git<'_>,
    root: &Path,
    changes: &[RawChange<'_>],
    tracked: Tracked<'_>,
) -> Result<(), &'static str> {
    let (removes, writes): (Vec<&RawChange<'_>>, Vec<_>) = changes
        .iter()
        .partition(|change| change.status == Status::Deleted);
    let root = Below::open(root).map_err(|_| IN_THE_WAY)?;
    let mut found = Vec::new();
    for change in &writes {
        on_disk(&root, change.path, change.new_mode, &mut found)?;
    }
    if found.is_empty() {
        return Ok(());
    }
    let text = |path: &[u8]| String::from_utf8(path.to_vec()).ok();
    let removed: Vec<String> = removes
        .iter()
        .filter_map(|change| text(change.path))
        .collect();
    let mut asked = BTreeSet::new();
    let mut aliases = Vec::with_capacity(found.len());
    for item in &found {
        let path = text(&item.path).ok_or(IN_THE_WAY)?;
        let lower = path.to_lowercase();
        let alias: Vec<&String> = removed
            .iter()
            .filter(|other| other.to_lowercase() == lower && same_file(&root, &path, other))
            .collect();
        asked.extend(alias.iter().map(|other| (*other).clone()));
        asked.insert(path.clone());
        aliases.push((path, alias));
    }
    let before: BTreeSet<String> = writes
        .iter()
        .filter(|change| change.status != Status::Added)
        .filter_map(|change| text(change.path))
        .chain(removed.iter().cloned())
        .collect();
    let held = match tracked {
        Tracked::OwnersIndex(from) => indexed(git, from, asked, &before)?,
        Tracked::FromTree => before,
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
    root: &Below,
    path: &[u8],
    mode: u32,
    found: &mut Vec<Found>,
) -> Result<(), &'static str> {
    for part in folders_of(path).chain([path]) {
        let whole = part.len() == path.len();
        match root.stood(part).map_err(|_| IN_THE_WAY)? {
            Stood::Nothing => return Ok(()),
            Stood::Thing(_) => {
                found.push(Found {
                    path: part.to_vec(),
                    parent: !whole,
                });
                return Ok(());
            }
            Stood::Folder(_) if whole && mode != SUBMODULE => folder_files(root, part, found)?,
            Stood::Folder(_) => {}
        }
    }
    Ok(())
}

/// Adds every entry under a folder that is not itself a folder, links not followed.
fn folder_files(root: &Below, folder: &[u8], found: &mut Vec<Found>) -> Result<(), &'static str> {
    let mut folders = vec![folder.to_vec()];
    let mut seen = 0;
    while let Some(folder) = folders.pop() {
        for (name, _) in root.names(&folder).map_err(|_| IN_THE_WAY)? {
            seen += 1;
            if seen > FOLDER_FILES_MAX {
                return Err(IN_THE_WAY);
            }
            let path = [&folder[..], b"/", &name].concat();
            match root.stood(&path).map_err(|_| IN_THE_WAY)? {
                Stood::Folder(_) => folders.push(path),
                Stood::Thing(_) => found.push(Found {
                    path,
                    parent: false,
                }),
                Stood::Nothing => {}
            }
        }
    }
    Ok(())
}

/// Whether two relative paths name one file, as two letter cases do on some disks.
fn same_file(root: &Below, one: &str, other: &str) -> bool {
    let mark = |path: &str| match root.stood(path.as_bytes()) {
        Ok(Stood::Thing(mark)) => Some(mark),
        _ => None,
    };
    mark(one).is_some_and(|found| mark(other).is_some_and(|other| found.one_file(&other)))
}

/// Those of `asked` that the index of the folder git runs in holds, by their exact names.
/// One run names every path the index holds in another way than the commit `from` does. The
/// index holds any other path when that commit does, and is asked for the paths named.
/// Inputs: the git, the commit, the paths and those of the change that `from` holds.
fn indexed(
    git: &Git<'_>,
    from: &str,
    asked: BTreeSet<String>,
    before: &BTreeSet<String>,
) -> Result<BTreeSet<String>, &'static str> {
    let differs = git.output(&Verb::StagedNames {
        commit: from.to_owned(),
    })?;
    let differs: BTreeSet<&[u8]> = differs.split(|byte| *byte == 0).collect();
    let (asked, same): (Vec<String>, Vec<String>) = asked
        .into_iter()
        .partition(|path| differs.contains(path.as_bytes()));
    let mut held: BTreeSet<String> = same
        .into_iter()
        .filter(|path| before.contains(path))
        .collect();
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
