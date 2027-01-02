//! What an agent's records and copies hold of its project's folder, rewritten when that
//! folder moves.

use super::activity::{self, Told};
use super::records::State;
use super::terminal::Shell;
use super::trashing::Taken;
use super::turn::Turn;
use super::{AgentCaps, aside, discarded_git, failed, now_ms};
use crate::plain_file;
use kernel_common::names::CRAZYAGENT_DIRECTORY;
use kernel_storage::folder::moved;
use sdk::Refusal;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

/// The most bytes of one git link file that is rewritten.
const LINK_BYTES_MAX: u64 = 64 * 1024;

const FAILED: &str = "projects_move_links_failed";

/// What keeps a project's folder where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AtWork {
    /// An agent works there, or one's work is neither accepted nor discarded.
    Agent,
    /// A shell is open there, or that can't be told.
    Shell,
    /// No shell is open there, but something one of an earlier host started may still run.
    Unended,
    /// A Trash command that outlasted its call may still move the folder.
    Trash,
}

/// What the shells of a project leave in its folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Terminals {
    /// One is open, or that can't be told.
    Open,
    /// None is open, but something a sandboxed one of an earlier host started may still run.
    Unended,
}

impl AgentCaps {
    /// What is at work in a project now. Input: the project id. Output: it, an agent before a
    /// shell, or none.
    pub(crate) fn at_work(&self, project: &str) -> Option<AtWork> {
        self.working_in(&mut self.held(), project)
    }

    /// Runs `work` while nothing is at work in a project and no agent or shell of any project
    /// starts. What is open can be looked at and typed into meanwhile. Inputs: the project id and
    /// the work, which asks nothing of the agents and gets what keeps every start in this project
    /// refused for as long as it is held. Output: what the work answers.
    ///
    /// # Errors
    ///
    /// What is at work in the project, with the work not run.
    pub(crate) fn while_closed<T>(
        &self,
        project: &str,
        work: impl FnOnce(Taken) -> T,
    ) -> Result<T, AtWork> {
        let mut held = self.held();
        match self.working_in(&mut held, project) {
            Some(at_work) => Err(at_work),
            None => {
                let taken = self.trashing.take(project);
                Ok(held.apart(|| work(taken)))
            }
        }
    }

    /// Refuses what starts something in a project, or opens an agent there again, while its folder
    /// may still be on its way to the Trash. Input: the project id.
    ///
    /// # Errors
    ///
    /// `agents_project_trashing`.
    pub(super) fn stays(&self, project: &str) -> Result<(), Refusal> {
        match self.trashing.has(project) {
            true => Err(failed("agents_project_trashing")),
            false => Ok(()),
        }
    }

    fn working_in(&self, held: &mut Turn<'_>, project: &str) -> Option<AtWork> {
        if self.trashing.has(project) {
            return Some(AtWork::Trash);
        }
        let agent = held.records.all().any(|record| {
            let closed = matches!(record.state, State::Accepted | State::Discarded);
            record.project == project && !closed
        });
        if agent {
            return Some(AtWork::Agent);
        }
        self.terminals_left(held, Some(project))
            .map(|left| match left {
                Terminals::Open => AtWork::Shell,
                Terminals::Unended => AtWork::Unended,
            })
    }

    /// What the shells of a project, or of any for none, leave there, which is asked before its
    /// folder is moved. One whose end could not be confirmed is open until the owner closed it
    /// knowing that, and those of an earlier host are known by the file it left. Inputs: the turn and
    /// the project. Output: none when nothing is known to be left.
    pub(super) fn terminals_left(
        &self,
        held: &mut Turn<'_>,
        project: Option<&str>,
    ) -> Option<Terminals> {
        let counts = |of: &str| project.is_none_or(|named| named == of);
        let open =
            |shell: &Shell| counts(&shell.project) && (shell.unsure || self.shell_runs(shell));
        if self.reap(held).is_err()
            || held.shells.values().any(open)
            || held.unsure.all().any(|(_, of)| counts(of))
        {
            return Some(Terminals::Open);
        }
        held.unended
            .earlier_may_remain(project)
            .then_some(Terminals::Unended)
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

    /// Points a moved project's git links at its new folder as [`relink`] does, and has the
    /// project's activity name each agent copy whose links could not be changed. Inputs: the
    /// project and both folders. Output: whether any link could not.
    ///
    /// # Errors
    ///
    /// `projects_move_links_failed`.
    pub(crate) fn relinked(
        &self,
        project: &str,
        from: &Path,
        to: &Path,
    ) -> Result<bool, &'static str> {
        let left = relink(from, to)?;
        let held = self.held();
        let theirs = held.records.all().filter(|record| {
            record.project == project && left.contains(OsStr::new(record.id.as_str()))
        });
        for record in theirs {
            activity::tell(self.layout.state_root(), record, Told::Unlinked, now_ms());
        }
        Ok(!left.is_empty())
    }
}

/// Whether nothing is at a path, by the error of looking at it.
fn absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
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
        Err(error) if !absent(&error) => Err(error),
        _ => Ok(Vec::new()),
    }
}

/// The size of the plain file at a path below `root`, none when there is none or a folder on
/// the way is a link, so a write there would not stay under `root`.
fn plain_below(root: &Path, path: &Path) -> io::Result<Option<u64>> {
    let Ok(below) = path.strip_prefix(root) else {
        return Ok(None);
    };
    let mut at = root.to_path_buf();
    let mut parts = below.iter().peekable();
    while let Some(part) = parts.next() {
        at.push(part);
        let found = match fs::symlink_metadata(&at) {
            Err(error) if absent(&error) => return Ok(None),
            found => found?,
        };
        if parts.peek().is_none() {
            return Ok(found.is_file().then_some(found.len()));
        }
        if !found.is_dir() {
            return Ok(None);
        }
    }
    Ok(None)
}

/// Rewrites the paths inside `from` that the lines of one git link file name, after `prefix`,
/// to the same places inside `to`. Only a plain file of the folder is read, and the new text
/// replaces it by a rename, so nothing is written through a link. A file with a path this system
/// cannot hold is an error and stays as it is. Output: whether the file
/// names no place inside `from` any more, no for one that is too large to be read.
fn rewrite(root: &Path, file: &Path, prefix: &[u8], from: &Path, to: &Path) -> io::Result<bool> {
    let Some(size) = plain_below(root, file)? else {
        return Ok(true);
    };
    if size > LINK_BYTES_MAX {
        return Ok(false);
    }
    let mut text = Vec::new();
    plain_file::opened(file)?
        .take(LINK_BYTES_MAX)
        .read_to_end(&mut text)?;
    let mut changed = false;
    let mut next = Vec::with_capacity(text.len());
    for line in text.split_inclusive(|byte| *byte == b'\n') {
        let body = line.strip_suffix(b"\n").unwrap_or(line);
        let there = body.strip_prefix(prefix).map(|path| moved(path, from, to));
        match there.transpose()?.flatten() {
            Some(there) => {
                changed = true;
                next.extend_from_slice(prefix);
                next.extend_from_slice(&there);
                next.extend_from_slice(&line[body.len()..]);
            }
            None => next.extend_from_slice(line),
        }
    }
    if !changed {
        return Ok(true);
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
        .and_then(|()| made.write_all(&next))
        .and_then(|()| made.sync_all())
        .and_then(|()| fs::rename(&staged, file));
    if done.is_err() {
        let _ = fs::remove_file(&staged);
    }
    done.map(|()| true)
}

/// Points the git links of a moved project's agent copies and worktrees at its new folder:
/// the project's note of each worktree inside it, that worktree's note back, and the objects
/// an agent's own git folder borrows, in its copy or set aside. Worktrees outside the project
/// are left as they are, and a link that cannot be changed is passed over. A second run
/// changes nothing. Inputs: the folder the project was in and the one it is in. Output: the
/// names of the copies and worktrees with a link that was passed over, and that of a folder
/// of them that cannot be read.
///
/// # Errors
///
/// `projects_move_links_failed` for a failure that another try may not have.
pub(crate) fn relink(from: &Path, to: &Path) -> Result<BTreeSet<OsString>, &'static str> {
    const NOTE: &[(&str, &[u8])] = &[("gitdir", b"")];
    const COPY: &[(&str, &[u8])] = &[(".git", b"gitdir: "), (".git/objects/info/alternates", b"")];
    const KEPT: &[(&str, &[u8])] = &[("objects/info/alternates", b"")];
    let (mut left, mut failed) = (BTreeSet::new(), false);
    let mut done = |place: &Path, done: io::Result<bool>| {
        match done {
            Ok(true) => return,
            Ok(false) => eprintln!("projects_move_link_skipped too large"),
            Err(error) if unwritable(&error) => {
                eprintln!("projects_move_link_skipped {error}");
            }
            Err(error) => {
                eprintln!("projects_move_link_failed {}", error.kind());
                failed = true;
                return;
            }
        }
        left.extend(place.file_name().map(OsStr::to_os_string));
    };
    for (parent, links) in [
        (to.join(".git/worktrees"), NOTE),
        (to.join(CRAZYAGENT_DIRECTORY).join("worktrees"), COPY),
        (to.join(discarded_git::FOLDER), KEPT),
    ] {
        let found = folders(&parent).map_err(|error| done(&parent, Err(error)));
        let stays = |place: &PathBuf| !place.file_name().is_some_and(aside::is_aside);
        for place in found.unwrap_or_default().into_iter().filter(stays) {
            for (link, prefix) in links {
                done(&place, rewrite(to, &place.join(link), prefix, from, to));
            }
        }
    }
    if failed { Err(FAILED) } else { Ok(left) }
}

/// Whether a file could not be read or changed for a reason that another try does not change.
fn unwritable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied
            | io::ErrorKind::ReadOnlyFilesystem
            | io::ErrorKind::IsADirectory
            | io::ErrorKind::InvalidInput
    )
}

#[cfg(test)]
#[path = "project_move_tests.rs"]
mod tests;
