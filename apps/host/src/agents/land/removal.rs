use std::sync::MutexGuard;

use landing::Verb;
use sdk::Refusal;

use super::super::reads::READING;
use super::super::records::Record;
use super::super::{AgentCaps, Held, failed};
use super::steps::at;
use super::{open, remove_real_folder};
use crate::project_policy::caches;

/// The refusal of a change of an agent whose copy is being deleted.
const REMOVING: &str = "agents_copy_removing";

/// Keeps an agent apart while its copy is read or deleted outside the hold on all agents: until
/// this is dropped nothing starts in the copy, reads it or decides on it. It is never dropped
/// under that hold, which it takes.
pub(in super::super) struct Apart<'a> {
    caps: &'a AgentCaps,
    id: String,
    over: bool,
}

impl<'a> Apart<'a> {
    pub(in super::super) fn new(caps: &'a AgentCaps, held: &mut Held, id: &str) -> Self {
        let new = held.apart.insert(id.to_owned());
        assert!(new, "an agent is kept apart by one at a time");
        Self {
            caps,
            id: id.to_owned(),
            over: false,
        }
    }

    /// Ends it. Output: the hold on all agents, which nothing had in between.
    pub(in super::super) fn over(mut self) -> MutexGuard<'a, Held> {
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
    /// Refuses an agent whose copy is read for a discard that goes on, or is being deleted.
    pub(in super::super) fn not_apart(held: &Held, id: &str) -> Result<(), Refusal> {
        if !held.apart.contains(id) {
            return Ok(());
        }
        let reading = held.records.get(id).is_some_and(|of| open(of).is_ok());
        Err(failed(if reading { READING } else { REMOVING }))
    }

    /// Notes in a closed agent's record whether its copy is being deleted, so that a host that
    /// stops meanwhile goes on with it at its next look. A disk without room for the note does
    /// not keep the copy.
    pub(in super::super) fn noted_going(held: &mut Held, id: &str, going: bool) {
        let noted = held.records.get(id).filter(|of| of.copy_goes != going);
        let Some(mut record) = noted.cloned() else {
            return;
        };
        record.copy_goes = going;
        if Self::put(held, record.clone()).is_err() {
            held.records.hold(record);
        }
    }

    /// Deletes the copy of a closed agent, or all that is left of one, while every other agent goes
    /// on. Inputs: what keeps it apart and its record. Output: the hold on all agents, and how it
    /// went.
    pub(in super::super) fn deleted<'a>(
        &'a self,
        apart: Apart<'a>,
        record: &Record,
    ) -> (MutexGuard<'a, Held>, Result<(), &'static str>) {
        at("copy goes");
        let removed = self.remove_folders(record);
        let mut held = apart.over();
        let removed = removed.and_then(|()| self.remove_branch(record));
        Self::noted_going(&mut held, &record.id, false);
        (held, removed)
    }

    /// Removes an agent's worktree, its admin folder, its branch and its own tool caches. Each
    /// folder must be the real folder at its own path, so a link removes nothing outside the
    /// project. Nothing is removed where git may not change the project
    /// ([`super::super::git::Git::may_change`]).
    pub(in super::super) fn remove_copy(&self, record: &Record) -> Result<(), &'static str> {
        self.remove_folders(record)?;
        self.remove_branch(record)
    }

    fn remove_folders(&self, record: &Record) -> Result<(), &'static str> {
        self.git(&record.root).may_change()?;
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

#[cfg(test)]
#[path = "removal_tests.rs"]
mod tests;
