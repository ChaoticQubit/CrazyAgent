//! The entries git keeps of a project's working copies, one folder each in `.git/worktrees`.
//! Those of agents whose copy is gone are removed here, and no copy is added that would leave
//! the app's own git no room to work.

use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};

use kernel_common::names::CRAZYAGENT_DIRECTORY;
use sdk::Refusal;

use super::aside::remove_real_folder;
use super::own_branch::{On, checked_out};
use super::records::State;
use super::{AgentCaps, Held, failed};
use crate::plain_file;

/// The refusal of one more copy in a project that has too many, and of its git once they are
/// too many to run it.
pub(super) const TOO_MANY: &str = "agents_too_many_copies";

/// The most entries a project may have for one more copy to be added, the owner's own
/// counted. The Linux sandbox helper holds 1024 paths, 16 for the project and 4 for each
/// entry, which is 252 entries. Elsewhere a listing of the copies holds
/// [`landing::LISTING_ENTRIES_MAX`]. Both leave room for a change's own entry and for some
/// the owner adds.
const ENTRIES_MAX: usize = if cfg!(target_os = "linux") {
    240
} else {
    landing::LISTING_ENTRIES_MAX - 12
};

/// The most bytes of the file that names an entry's copy.
const LINK_BYTES_MAX: u64 = 8 * 1024;

fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

fn is_absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

/// The entries of a project, none when its folder of them is not a real one or cannot be read.
fn entries(root: &Path) -> Vec<PathBuf> {
    let folder = root.join(".git/worktrees");
    if !is_folder(&root.join(".git")) || !is_folder(&folder) {
        return Vec::new();
    }
    let found = fs::read_dir(&folder).into_iter().flatten().flatten();
    found.map(|entry| entry.path()).collect()
}

/// Whether a project has as many entries as it may have. Input: its folder.
pub(super) fn full(root: &Path) -> bool {
    entries(root).len() >= ENTRIES_MAX
}

/// Whether a name is one the host gives an agent: `ag-`, a time and a number.
pub(super) fn is_agent(name: &str) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let parts = name
        .strip_prefix("ag-")
        .and_then(|rest| rest.split_once('-'));
    parts.is_some_and(|(time, count)| number(time) && number(count))
}

/// Whether an agent's copy is seen to be gone from the project's own folder. A link, a file or
/// anything unreadable on the way is no such sight.
fn copy_gone(root: &Path, name: &str) -> bool {
    let mut at = root.to_path_buf();
    for part in [CRAZYAGENT_DIRECTORY, "worktrees"] {
        at.push(part);
        if is_absent(&at) {
            return true;
        }
        if !is_folder(&at) {
            return false;
        }
    }
    is_absent(&at.join(name))
}

/// Whether an entry is what is left of an agent's copy that is gone: it has the name the host
/// gives, is on that agent's branch, names the place the host makes that copy at in this very
/// project, is locked by nobody, and nothing is at that place. Inputs: the project's folder, the
/// entry and its name.
fn left_behind(root: &Path, entry: &Path, name: &str) -> bool {
    if !is_agent(name) || !is_folder(entry) || !is_absent(&entry.join("locked")) {
        return false;
    }
    let mut named = String::new();
    let read = plain_file::opened(&entry.join("gitdir"))
        .and_then(|file| file.take(LINK_BYTES_MAX).read_to_string(&mut named));
    let copy = Path::new(CRAZYAGENT_DIRECTORY)
        .join("worktrees")
        .join(name)
        .join(".git");
    let named = Path::new(named.strip_suffix('\n').unwrap_or(&named));
    let ours = named == root.join(&copy) || named == Path::new("../../..").join(&copy);
    read.is_ok()
        && ours
        && checked_out(entry) == Some(On::Branch(format!("agent/{name}")))
        && copy_gone(root, name)
}

impl AgentCaps {
    /// Removes the entries of a project that agents left behind. An agent whose work is neither
    /// accepted nor discarded keeps its entry, and so does one whose record cannot be read. The
    /// branches stay. Inputs: what is held, so no copy is made meanwhile, and the project.
    fn sweep_entries(held: &Held, root: &Path) {
        for entry in entries(root) {
            let Some(name) = entry.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let closed = match held.records.get(name) {
                Some(record) => matches!(record.state, State::Accepted | State::Discarded),
                None => held.records.is_absent(name),
            };
            if closed
                && left_behind(root, &entry, name)
                && let Err(code) = remove_real_folder(&entry)
            {
                eprintln!("{code} entry={name}");
            }
        }
    }

    /// Removes what agents left behind in every project that has open work.
    pub(super) fn sweep_open_projects(held: &Held) {
        let open = held.records.all();
        let open = open.filter(|one| !matches!(one.state, State::Accepted | State::Discarded));
        for root in open.map(|record| &record.root).collect::<BTreeSet<_>>() {
            Self::sweep_entries(held, root);
        }
    }

    /// Refuses one more copy in a project that has as many as its git can work with, once those
    /// left behind are removed. Inputs: what is held and the project.
    ///
    /// # Errors
    ///
    /// [`TOO_MANY`], with nothing made.
    pub(super) fn room(held: &Held, root: &Path) -> Result<(), Refusal> {
        Self::sweep_entries(held, root);
        match full(root) {
            true => Err(failed(TOO_MANY)),
            false => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
