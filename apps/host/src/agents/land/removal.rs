use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use landing::Verb;

use super::super::activity::{self, Told};
use super::super::aside::late::{self, Since};
use super::super::records::{Record, Removal, State};
use super::super::turn::Turn;
use super::super::{AgentCaps, Held, aside, git, now_ms};
use super::steps::at;
use crate::project_policy::caches;

impl AgentCaps {
    /// Notes in a closed agent's record how far the deletion of its copy is. A disk without room
    /// for the note does not keep the copy. One that begins is noted with the moment.
    pub(in super::super) fn noted_removal(held: &mut Held, id: &str, removal: Removal) {
        let noted = held.records.get(id).filter(|of| of.removal != removal);
        if let Some(mut record) = noted.cloned() {
            record.removal = removal;
            Self::kept_noted(held, record);
        }
    }

    /// Notes that the deletion of a copy begins, unless one goes on already, at a moment
    /// that whatever is written into the copy from then on comes after. Inputs: what is held, the
    /// agent and up to when what is in the copy was read, 0 for one that goes as it is.
    pub(in super::super) fn noted_begun(held: &mut Held, id: &str, read_ms: u64) {
        let noted = held.records.get(id);
        if let Some(mut record) = noted.filter(|of| of.removal != Removal::Going).cloned() {
            record.removal = Removal::Going;
            record.removal_ms = late::passed();
            record.read_ms = read_ms;
            Self::kept_noted(held, record);
        }
    }

    /// Saves a note in a record, which this host keeps when the disk does not take it.
    fn kept_noted(held: &mut Held, record: Record) {
        if Self::put(held, record.clone()).is_err() {
            held.records.hold(record);
        }
    }

    /// Has a copy stay until the owner removes it.
    pub(in super::super) fn only_by_owner(held: &mut Held, id: &str) {
        let noted = held.records.get(id).filter(|of| !of.copy_changed);
        if let Some(mut record) = noted.cloned() {
            record.copy_changed = true;
            Self::kept_noted(held, record);
        }
    }

    /// Removes the copy of a closed agent, or all that is left of one, as [`Self::copy_out`] does,
    /// while every agent can be looked at. One that fails is not tried again by itself: a copy that
    /// was whole before and still stands is whole, and Activity tells of any other that stands. One
    /// git could not start for is as it was. Inputs: the turn, the record as it was before the
    /// press, and since when what is written into the copy keeps it, none for one the owner has
    /// deleted as it is. Output: done, or why the copy, its admin folder or its branch is still there.
    pub(in super::super) fn deleted(
        &self,
        held: &mut Turn<'_>,
        record: &Record,
        since: Option<Since>,
    ) -> Result<(), &'static str> {
        let removed = held.apart(|| {
            at("copy goes");
            self.copy_out(record, since)
        });
        let stands = stands(&Self::worktree(record));
        let now = match removed {
            Ok(()) => Removal::None,
            Err(code) if git::unstarted(code) => record.removal,
            Err(_) if record.removal == Removal::None && stands => Removal::None,
            Err(_) => Removal::Failed,
        };
        Self::noted_removal(held, &record.id, now);
        let Err(code) = removed else {
            return removed;
        };
        if now == Removal::None && !git::unstarted(code) {
            Self::only_by_owner(held, &record.id);
        }
        let news = now == Removal::Failed && record.removal != now && stands;
        if news && !matches!(code, aside::UNSAFE | aside::HOLDS_DISK) {
            let told = Told::CopyInPart;
            activity::tell(self.layout.state_root(), record, told, now_ms());
        }
        removed
    }

    /// Has Activity say so when a copy stays for a disk that is mounted in it. Inputs: the record
    /// and how the removal of its copy went. Output: that, as a caller is told it.
    pub(in super::super) fn disk_told(
        &self,
        record: &Record,
        removed: Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        removed.map_err(|code| {
            if code != aside::HOLDS_DISK {
                return code;
            }
            let told = Told::CopyHoldsDisk;
            activity::tell(self.layout.state_root(), record, told, now_ms());
            aside::UNREMOVED
        })
    }

    /// Removes an agent's copy as [`Self::copy_out`] does and tells of a disk in it. What was written
    /// into one whose deletion had begun since then keeps it.
    pub(in super::super) fn remove_copy(&self, record: &Record) -> Result<(), &'static str> {
        let begun = record.removal != Removal::None;
        let since = begun.then(|| record.since());
        self.disk_told(record, self.copy_out(record, since))
    }

    /// Removes an agent's worktree, its admin folder, its branch and its own tool caches. The
    /// worktree goes out of its place whole or stays there whole, and is deleted meanwhile. One that
    /// cannot be looked at stays, and no git starts for it. Each
    /// folder must be the real folder at its own path, so a link removes nothing outside the
    /// project. Nothing is removed where git may not change the project
    /// ([`super::super::git::Git::may_change`]). Inputs: the record and since when what is written
    /// into the worktree keeps it, beside the others and told of, none for one that goes as it is.
    fn copy_out(&self, record: &Record, since: Option<Since>) -> Result<(), &'static str> {
        aside::is_real(&Self::worktree(record))?;
        let git = self.git(&record.root);
        git.may_change()?;
        self.set_copy_aside(record, since)?;
        self.reads.looks.forget(&record.id);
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

impl Record {
    /// The moments up to which a deletion that was begun had read the copy, from when it began where
    /// the record does not say when it was read. The host takes files out of a discarded agent's
    /// copy after that, up to when the deletion began.
    pub(in crate::agents) fn since(&self) -> Since {
        let files = match self.read_ms {
            0 => self.removal_ms,
            read => read,
        };
        let folders = match self.state {
            State::Discarded => self.removal_ms,
            _ => files,
        };
        Since { files, folders }
    }
}

/// Whether anything stands at a copy's path, yes when that cannot be told.
fn stands(copy: &Path) -> bool {
    !fs::symlink_metadata(copy).is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

#[cfg(test)]
#[path = "removal_tests.rs"]
pub(in crate::agents) mod tests;

#[cfg(test)]
#[path = "hold_tests.rs"]
pub(super) mod hold_tests;

#[cfg(test)]
#[path = "late_tests.rs"]
mod late_tests;

#[cfg(all(test, target_os = "macos"))]
#[path = "removal_state_tests.rs"]
mod state_tests;
