//! What an agent's records and copies hold of its project's folder, rewritten when that
//! folder moves.

use super::{AgentCaps, discarded_git};
use crate::plain_file;
use kernel_common::names::CRAZYAGENT_DIRECTORY;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// The most bytes of one git link file that is rewritten.
const LINK_BYTES_MAX: u64 = 64 * 1024;

const FAILED: &str = "projects_move_links_failed";

impl AgentCaps {
    /// Whether a project has a shell open. Input: the project id. Output: the answer, true
    /// when it can't be told.
    pub(crate) fn has_shell(&self, project: &str) -> bool {
        let mut held = self.held();
        if self.reap(&mut held).is_err() {
            return true;
        }
        held.shells.values().any(|shell| shell.project == project)
    }

    /// Points every record of a project whose folder was `from` at `to`, so its history,
    /// undo and restore find it there. A second run changes nothing. Inputs: the project and
    /// both folders.
    ///
    /// # Errors
    ///
    /// `projects_move_records_failed` when a record can't be saved.
    pub(crate) fn repoint(
        &self,
        project: &str,
        from: &Path,
        to: &Path,
    ) -> Result<(), &'static str> {
        let mut held = self.held();
        let stale: Vec<_> = held
            .records
            .all()
            .filter(|record| record.project == project && record.root == from)
            .cloned()
            .collect();
        for mut record in stale {
            record.root = to.to_path_buf();
            held.records
                .put(record)
                .map_err(|_| "projects_move_records_failed")?;
        }
        Ok(())
    }
}

/// What lies directly in `parent` and is a folder itself. A link, to a folder or as
/// `parent`, counts as nothing there.
fn folders(parent: &Path) -> io::Result<Vec<PathBuf>> {
    match fs::symlink_metadata(parent) {
        Ok(found) if found.is_dir() => fs::read_dir(parent)?
            .filter_map(|listed| {
                listed
                    .and_then(|one| Ok(one.file_type()?.is_dir().then(|| one.path())))
                    .transpose()
            })
            .collect(),
        _ => Ok(Vec::new()),
    }
}

/// Whether every folder of `path` below `root` is a real folder, so a write under it stays
/// under `root`.
fn real_below(root: &Path, path: &Path) -> bool {
    let Ok(below) = path.strip_prefix(root) else {
        return false;
    };
    let mut at = root.to_path_buf();
    below.parent().into_iter().flatten().all(|part| {
        at.push(part);
        fs::symlink_metadata(&at).is_ok_and(|found| found.is_dir())
    })
}

/// Rewrites the paths inside `from` that the lines of one git link file name, after `prefix`,
/// to the same places inside `to`. Only a plain file of the folder is read, and the new text
/// replaces it by a rename, so nothing is written through a link.
fn rewrite(root: &Path, file: &Path, prefix: &str, from: &Path, to: &Path) -> io::Result<()> {
    if !real_below(root, file)
        || !fs::symlink_metadata(file)
            .is_ok_and(|found| found.is_file() && found.len() <= LINK_BYTES_MAX)
    {
        return Ok(());
    }
    let mut text = String::new();
    if plain_file::opened(file)?
        .take(LINK_BYTES_MAX)
        .read_to_string(&mut text)
        .is_err()
    {
        return Ok(());
    }
    let mut changed = false;
    let mut next = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches('\n');
        let moved = body
            .strip_prefix(prefix)
            .and_then(|path| Path::new(path).strip_prefix(from).ok())
            .and_then(|below| to.join(below).to_str().map(str::to_owned));
        match moved {
            Some(path) => {
                changed = true;
                next.push_str(prefix);
                next.push_str(&path);
                next.push_str(&line[body.len()..]);
            }
            None => next.push_str(line),
        }
    }
    if !changed {
        return Ok(());
    }
    let staged = file.with_extension("crazyagent-moving");
    if fs::symlink_metadata(&staged).is_ok() {
        fs::remove_file(&staged)?;
    }
    let mut made = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)?;
    let done = fs::metadata(file)
        .and_then(|found| made.set_permissions(found.permissions()))
        .and_then(|()| made.write_all(next.as_bytes()))
        .and_then(|()| made.sync_all())
        .and_then(|()| fs::rename(&staged, file));
    if done.is_err() {
        let _ = fs::remove_file(&staged);
    }
    done
}

/// Points the git links of a moved project's agent copies and worktrees at its new folder:
/// the project's note of each worktree inside it, that worktree's note back, and the objects
/// an agent's own git folder borrows, in its copy or set aside. Worktrees outside the project are left as they are, and
/// a link that may not be written is passed over. A second run changes nothing. Inputs: the folder the project was in and the one it is in.
///
/// # Errors
///
/// `projects_move_links_failed`.
pub(crate) fn relink(from: &Path, to: &Path) -> Result<(), &'static str> {
    let mut failed = false;
    let mut point = |file: PathBuf, prefix: &str| match rewrite(to, &file, prefix, from, to) {
        Ok(()) => {}
        Err(error) if unwritable(&error) => {
            eprintln!("projects_move_link_skipped {}", error.kind());
        }
        Err(error) => {
            eprintln!("projects_move_link_failed {}", error.kind());
            failed = true;
        }
    };
    for note in folders(&to.join(".git/worktrees")).map_err(|_| FAILED)? {
        point(note.join("gitdir"), "");
    }
    for copy in folders(&to.join(CRAZYAGENT_DIRECTORY).join("worktrees")).map_err(|_| FAILED)? {
        point(copy.join(".git"), "gitdir: ");
        point(copy.join(".git/objects/info/alternates"), "");
    }
    for kept in folders(&to.join(discarded_git::FOLDER)).map_err(|_| FAILED)? {
        point(kept.join("objects/info/alternates"), "");
    }
    if failed { Err(FAILED) } else { Ok(()) }
}

/// Whether a file could not be changed for a reason that another try does not change.
fn unwritable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
    )
}

#[cfg(test)]
#[path = "project_move_tests.rs"]
mod tests;
