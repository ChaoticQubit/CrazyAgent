//! The git folder of a discarded agent's own copy, set aside in the project's repository,
//! which no confined agent can write, so a restore gives the copy its commits back.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::land::steps::did;
use super::records::Record;

/// The failure for a git folder that could not be set aside, put back or removed.
const FAILED: &str = "agents_own_branch_failed";

/// The folder of a project, below its own, that holds what is set aside by agent.
pub(super) const FOLDER: &str = ".git/crazyagent-discarded";

/// Whether a folder is at a path. Input: the path. Output: the answer, or
/// `agents_own_branch_failed` when it cannot be looked at.
fn is_folder(path: &Path) -> Result<bool, &'static str> {
    match fs::symlink_metadata(path) {
        Ok(found) => Ok(found.is_dir()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(_) => Err(FAILED),
    }
}

/// Where a record's git folder is set aside. Input: the record. Output: the place, or
/// `agents_own_branch_failed` when the folder above it is a link or no folder.
fn place(record: &Record) -> Result<PathBuf, &'static str> {
    let folder = record.root.join(FOLDER);
    match fs::symlink_metadata(&folder) {
        Ok(found) if !found.is_dir() => Err(FAILED),
        Err(error) if error.kind() != ErrorKind::NotFound => Err(FAILED),
        _ => Ok(folder.join(&record.id)),
    }
}

/// Removes what is set aside for a record. Input: the record. Output: done, also when there
/// is nothing, or `agents_own_branch_failed`.
pub(super) fn forget(record: &Record) -> Result<(), &'static str> {
    let kept = place(record)?;
    match is_folder(&kept)? {
        true => {
            did("remove folder");
            fs::remove_dir_all(kept).map_err(|_| FAILED)
        }
        false => Ok(()),
    }
}

/// Sets the git folder of an agent's own copy aside, in place of an earlier one. A copy
/// with no git folder of its own leaves nothing. Inputs: the record and the copy. Output:
/// done, or `agents_own_branch_failed` with the copy as it was.
pub(super) fn keep(record: &Record, copy: &Path) -> Result<(), &'static str> {
    let git = copy.join(".git");
    if !is_folder(&git)? {
        return Ok(());
    }
    forget(record)?;
    let kept = place(record)?;
    fs::create_dir_all(record.root.join(FOLDER)).map_err(|_| FAILED)?;
    fs::rename(git, kept).map_err(|_| FAILED)
}

/// Puts a git folder set aside back into a new copy, over its link into the project's
/// repository or where there is none. Inputs: the record and the copy. Output: whether there
/// was one, or `agents_own_branch_failed`.
pub(super) fn give_back(record: &Record, copy: &Path) -> Result<bool, &'static str> {
    let kept = place(record)?;
    if !is_folder(&kept)? {
        return Ok(false);
    }
    let git = copy.join(".git");
    match fs::remove_file(&git) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(FAILED),
        _ => {}
    }
    fs::rename(kept, git).map_err(|_| FAILED)?;
    Ok(true)
}

/// Sets the git folder of a copy a restore did not finish aside again, before that copy is
/// removed. Nothing is moved while one is already aside, since that is the agent's. Inputs:
/// the record and the copy. Output: done, or `agents_own_branch_failed`.
pub(super) fn keep_left(record: &Record, copy: &Path) -> Result<(), &'static str> {
    match is_folder(&place(record)?)? {
        true => Ok(()),
        false => keep(record, copy),
    }
}

/// Puts a git folder set aside back into a copy that has none, as a discard that stopped
/// half way leaves it. A failure goes to the log alone. Inputs: the record and the copy.
pub(super) fn back_if_missing(record: &Record, copy: &Path) {
    let missing = fs::symlink_metadata(copy.join(".git"))
        .is_err_and(|error| error.kind() == ErrorKind::NotFound);
    if missing && let Err(code) = give_back(record, copy) {
        eprintln!("{code} id={}", record.id);
    }
}
