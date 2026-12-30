//! The git folder of a discarded agent's own copy, set aside in the project's repository,
//! which no confined agent can write, so a restore gives the copy its commits back.

use std::fs;
use std::path::{Path, PathBuf};

use super::records::Record;

/// The failure for a git folder that could not be set aside, put back or removed.
const FAILED: &str = "agents_own_branch_failed";

/// The folder of a project, below its own, that holds what is set aside by agent.
pub(super) const FOLDER: &str = ".git/crazyagent-discarded";

fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

/// Where a record's git folder is set aside. Input: the record. Output: the place, or
/// `agents_own_branch_failed` when the folder above it is a link or no folder.
fn place(record: &Record) -> Result<PathBuf, &'static str> {
    let folder = record.root.join(FOLDER);
    match fs::symlink_metadata(&folder) {
        Ok(found) if !found.is_dir() => Err(FAILED),
        _ => Ok(folder.join(&record.id)),
    }
}

/// Removes what is set aside for a record. Input: the record. Output: done, also when there
/// is nothing, or `agents_own_branch_failed`.
pub(super) fn forget(record: &Record) -> Result<(), &'static str> {
    let kept = place(record)?;
    match is_folder(&kept) {
        true => fs::remove_dir_all(kept).map_err(|_| FAILED),
        false => Ok(()),
    }
}

/// Sets the git folder of an agent's own copy aside, in place of an earlier one. A copy
/// with no git folder of its own leaves nothing. Inputs: the record and the copy. Output:
/// done, or `agents_own_branch_failed` with the copy as it was.
pub(super) fn keep(record: &Record, copy: &Path) -> Result<(), &'static str> {
    let git = copy.join(".git");
    if !is_folder(&git) {
        return Ok(());
    }
    forget(record)?;
    let kept = place(record)?;
    fs::create_dir_all(record.root.join(FOLDER)).map_err(|_| FAILED)?;
    fs::rename(git, kept).map_err(|_| FAILED)
}

/// Puts a git folder set aside back into a new copy, over its link into the project's
/// repository. Inputs: the record and the copy. Output: whether there was one, or
/// `agents_own_branch_failed`.
pub(super) fn give_back(record: &Record, copy: &Path) -> Result<bool, &'static str> {
    let kept = place(record)?;
    if !is_folder(&kept) {
        return Ok(false);
    }
    let git = copy.join(".git");
    fs::remove_file(&git).map_err(|_| FAILED)?;
    fs::rename(kept, git).map_err(|_| FAILED)?;
    Ok(true)
}
