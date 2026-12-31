use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use landing::Verb;
use sdk::Refusal;

use super::super::activity::{self, Told};
use super::super::git;
use super::super::hold::Hold;
use super::super::records::{Record, Removal};
use super::super::{AgentCaps, Held, failed, now_ms};
use super::steps::at;
use super::{UNSAFE, remove_real_folder};
use crate::project_policy::caches;

/// The refusal of a change of an agent whose copy is being deleted.
pub(in super::super) const REMOVING: &str = "agents_copy_removing";

/// Keeps an agent apart while its copy is read or deleted outside the hold on all agents: until
/// this is dropped nothing starts in the copy, reads it or decides on it. It is never dropped
/// under that hold, which it takes.
pub(in super::super) struct Apart<'a> {
    caps: &'a AgentCaps,
    id: String,
    over: bool,
}

impl<'a> Apart<'a> {
    /// Begins it. Inputs: the provider, what is held, the agent and what its calls are refused with
    /// meanwhile.
    pub(in super::super) fn new(
        caps: &'a AgentCaps,
        held: &mut Held,
        id: &str,
        refusal: &'static str,
    ) -> Self {
        let before = held.apart.insert(id.to_owned(), refusal);
        assert!(before.is_none(), "an agent is kept apart by one at a time");
        Self {
            caps,
            id: id.to_owned(),
            over: false,
        }
    }

    /// Has the agent's calls be told from now on that its copy is being deleted.
    pub(in super::super) fn removing(&self, held: &mut Held) {
        let before = held.apart.insert(self.id.clone(), REMOVING);
        assert!(before.is_some(), "it is still kept apart");
    }

    /// Ends it. Output: the hold on all agents, which nothing had in between.
    pub(in super::super) fn over(mut self) -> Hold<'a> {
        let mut held = self.caps.held();
        held.apart.remove(&self.id);
        self.over = true;
        held
    }
}

impl Drop for Apart<'_> {
    fn drop(&mut self) {
        if !self.over {
            self.caps.held().apart.remove(&self.id);
        }
    }
}

impl AgentCaps {
    /// Refuses an agent whose copy is read for a decision that goes on, or is being deleted.
    pub(in super::super) fn not_apart(held: &Held, id: &str) -> Result<(), Refusal> {
        held.apart.get(id).map_or(Ok(()), |code| Err(failed(code)))
    }

    /// Notes in a closed agent's record how far the deletion of its copy is. A disk without room
    /// for the note does not keep the copy.
    pub(in super::super) fn noted_removal(held: &mut Held, id: &str, removal: Removal) {
        let noted = held.records.get(id).filter(|of| of.removal != removal);
        if let Some(mut record) = noted.cloned() {
            record.removal = removal;
            Self::kept_noted(held, record);
        }
    }

    /// Saves a note in a record, which this host keeps when the disk does not take it.
    pub(in super::super) fn kept_noted(held: &mut Held, record: Record) {
        if Self::put(held, record.clone()).is_err() {
            held.records.hold(record);
        }
    }

    /// Deletes the copy of a closed agent, or all that is left of one, while every other agent goes
    /// on. One that fails is not tried again by itself, and Activity says so when a part may be
    /// gone; one git could not start for stays as it was. Inputs: what keeps it apart and its record
    /// as it was before the press. Output: the hold on all agents, and how it went.
    pub(in super::super) fn deleted<'a>(
        &'a self,
        apart: Apart<'a>,
        record: &Record,
    ) -> (Hold<'a>, Result<(), &'static str>) {
        at("copy goes");
        let copy = Self::lease(record).path;
        let may = self.git(&record.root).may_change();
        let began = may.is_ok() && looked_at(&copy);
        let removed = may.and_then(|()| self.remove_folders(record));
        let mut held = apart.over();
        let removed = removed.and_then(|()| self.remove_branch(record));
        let whole = record.removal == Removal::None;
        let now = match removed {
            Ok(()) => Removal::None,
            Err(code) if git::unstarted(code) => record.removal,
            Err(code) if whole && (!began || code == UNSAFE) => Removal::None,
            Err(_) => Removal::Failed,
        };
        Self::noted_removal(&mut held, &record.id, now);
        let Err(code) = removed else {
            return (held, removed);
        };
        if now == Removal::None && !git::unstarted(code) {
            Self::only_by_owner(&mut held, &record.id);
        }
        if now == Removal::Failed && record.removal != now && code != UNSAFE && copy.exists() {
            let told = Told::CopyInPart;
            activity::tell(self.layout.state_root(), record, told, now_ms());
        }
        (held, removed)
    }

    /// Has a copy stay until the owner removes it.
    pub(in super::super) fn only_by_owner(held: &mut Held, id: &str) {
        if let Some(mut record) = held.records.get(id).cloned() {
            record.copy_changed = true;
            Self::kept_noted(held, record);
        }
    }

    /// Removes an agent's worktree, its admin folder, its branch and its own tool caches. Each
    /// folder must be the real folder at its own path, so a link removes nothing outside the
    /// project. Nothing is removed where git may not change the project
    /// ([`super::super::git::Git::may_change`]).
    pub(in super::super) fn remove_copy(&self, record: &Record) -> Result<(), &'static str> {
        self.git(&record.root).may_change()?;
        self.remove_folders(record)?;
        self.remove_branch(record)
    }

    fn remove_folders(&self, record: &Record) -> Result<(), &'static str> {
        let lease = Self::lease(record);
        remove_real_folder(&lease.path)?;
        at("copy removed");
        remove_real_folder(&lease.gitdir)
    }

    fn remove_branch(&self, record: &Record) -> Result<(), &'static str> {
        let git = self.git(&record.root);
        let branch = git.run(&Verb::BranchCommit {
            branch: record.branch.clone(),
        })?;
        if branch.code == 0 {
            let old = landing::object_id(&branch.out)?;
            git.output(&Verb::DropBranch {
                branch: record.branch.clone(),
                old,
            })?;
        }
        caches::discard_agent(&self.layout, &record.root, &record.id);
        Ok(())
    }
}

/// Whether what stands at a copy's path can be told. Of one that cannot be, nothing is removed.
fn looked_at(copy: &Path) -> bool {
    fs::symlink_metadata(copy).map_or_else(|error| error.kind() == ErrorKind::NotFound, |_| true)
}

#[cfg(test)]
#[path = "removal_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "hold_tests.rs"]
mod hold_tests;

#[cfg(all(test, target_os = "macos"))]
#[path = "removal_state_tests.rs"]
mod state_tests;
