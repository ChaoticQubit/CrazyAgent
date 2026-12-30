//! Brings the owner's newer commits into a stopped agent's copy.

use landing::{Lease, Verb, Why};
use sdk::Refusal;

use super::super::git::Git;
use super::super::own_branch;
use super::super::records::{Record, State};
use super::super::{AgentCaps, Held, failed, rejected};
use super::in_the_way::{self, Tracked};
use super::outside_merges::beside_own;
use super::steps::at;
use super::{change_id, open};

/// The refusal of an update both sides changed the same lines for, with the copy as it was.
const CONFLICT: &str = "agents_update_conflict";
/// The failure of an update whose files are in the copy while the agent's branch could not be
/// moved. The next update goes on from there.
const UNFINISHED: &str = "agents_update_unfinished";
/// How often the agent's branch is read again when it moved meanwhile.
const TRIES: usize = 3;
/// The message of the commit that joins the owner's branch to an agent's own commits.
const MESSAGE: &str = "Merge the owner's branch into this agent's work";
/// The most earlier updates kept whose commits the owner has since taken off the branch.
const BROUGHT_MAX: usize = 8;

/// Whether one commit is another or lies in its history. Inputs: the git and the two commits.
pub(in super::super) fn holds(
    git: &Git<'_>,
    older: &str,
    newer: &str,
) -> Result<bool, &'static str> {
    if older == newer {
        return Ok(true);
    }
    let ran = git.run(&Verb::IsAncestor {
        older: older.to_owned(),
        newer: newer.to_owned(),
    })?;
    landing::check::held(ran.code)
}

/// The commit an agent's branch is on in the project's git folder.
pub(super) fn tip_of(git: &Git<'_>, record: &Record) -> Result<String, &'static str> {
    let read = own_branch::tip(&record.root.join(".git"), &record.branch);
    read.map_or_else(
        || {
            git.id(&Verb::BranchCommit {
                branch: record.branch.clone(),
            })
        },
        Ok,
    )
}

/// One update: the agent's work as it stands and the commit brought in.
struct Update<'a> {
    git: &'a Git<'a>,
    record: &'a Record,
    snapshot: &'a str,
    tree: &'a str,
    target: &'a str,
}

impl Update<'_> {
    /// The agent's files with the target's changes in them. Where both changed the same lines,
    /// what the agent's own history holds of the target's counts as settled there. Input: the
    /// agent's last commit. Output: the tree, or [`CONFLICT`].
    fn merged(&self, own: &str) -> Result<String, &'static str> {
        let from =
            |base: &str| AgentCaps::merge(self.git, base, self.snapshot, self.target, CONFLICT);
        let base = &self.record.base;
        match from(base) {
            Err(CONFLICT) if own != base => match self.met(own)? {
                Some(met) => from(&met),
                None => Err(CONFLICT),
            },
            merged => merged,
        }
    }

    /// The newest commit of the target's history the agent's own commits hold, none when that is
    /// not newer than the agent's base.
    fn met(&self, own: &str) -> Result<Option<String>, &'static str> {
        let best = |lease: Option<Lease>| {
            self.git.run(&Verb::MergeBase {
                lease,
                ours: own.to_owned(),
                theirs: self.target.to_owned(),
            })
        };
        let ran = match self.record.own_branch {
            true => beside_own(self.record, own, |lease| best(Some(lease)))?,
            false => best(None)?,
        };
        if ran.code != 0 {
            return Ok(None);
        }
        let met = landing::object_id(&ran.out)?;
        let newer = met != self.record.base && holds(self.git, &self.record.base, &met)?;
        Ok(newer.then_some(met))
    }

    /// Where the agent's branch in the project goes from `tip`: to the target when it holds no
    /// commit of the agent's own, nowhere when it holds the target, else to a new commit over
    /// both. That commit holds what the agent committed, so what it did not commit stays
    /// uncommitted, unless the two only fit with the rest of its files. Inputs: the tip and
    /// the merged tree.
    fn next(&self, tip: &str, merged: &str) -> Result<String, &'static str> {
        let (git, target) = (self.git, self.target);
        if self.record.own_branch || tip == self.record.base || holds(git, tip, target)? {
            return Ok(target.to_owned());
        }
        if holds(git, target, tip)? {
            return Ok(tip.to_owned());
        }
        let tree = if git.tree_of(tip)? == self.tree {
            merged.to_owned()
        } else {
            match AgentCaps::merge(git, &self.record.base, tip, target, CONFLICT) {
                Err(CONFLICT) => merged.to_owned(),
                tree => tree?,
            }
        };
        git.id(&Verb::Commit {
            tree,
            parents: vec![tip.to_owned(), target.to_owned()],
            identity: landing::engine_identity(),
            message: MESSAGE.to_owned(),
        })
    }

    /// Moves the agent's branch, from where it is now when it moved meanwhile. Inputs: the
    /// commit it was on, the one it goes to and the merged tree. Output: done, or
    /// [`UNFINISHED`].
    fn moved(&self, tip: String, next: String, merged: &str) -> Result<(), &'static str> {
        let (mut tip, mut next) = (tip, next);
        for _ in 0..TRIES {
            if next == tip {
                return Ok(());
            }
            let ran = self.git.run(&Verb::MoveBranch {
                branch: self.record.branch.clone(),
                new: next,
                old: tip.clone(),
                why: Why::Reset,
                id: change_id(&self.record.id),
                identity: landing::engine_identity(),
            })?;
            if ran.code == 0 {
                return Ok(());
            }
            let now = tip_of(self.git, self.record)?;
            if now == tip {
                break;
            }
            next = self.next(&now, merged)?;
            tip = now;
        }
        Err(UNFINISHED)
    }

    /// The commits earlier updates brought in that the target no longer holds, while the agent's
    /// own commits may. Input: the agent's last commit.
    fn brought(&self, own: &str) -> Result<Vec<String>, &'static str> {
        let record = self.record;
        let mut brought = record.brought.clone();
        let began = record.started_from.as_ref() == Some(&record.base);
        if began || own == record.base || holds(self.git, &record.base, self.target)? {
            return Ok(brought);
        }
        brought.retain(|commit| *commit != record.base);
        brought.push(record.base.clone());
        let over = brought.len().saturating_sub(BROUGHT_MAX);
        drop(brought.drain(..over));
        Ok(brought)
    }
}

impl AgentCaps {
    /// Merges the target branch's newer commits into a stopped agent's copy, and joins them to
    /// the agent's own commits. All of it is made before the first file is changed, so a
    /// refusal leaves the copy as it was. Then the files change, then the agent's branch, then
    /// the record. A stop between two of them loses nothing, and the next update goes on from
    /// there. A copy with a git folder of its own keeps its commits and its index as they are.
    pub(in super::super) fn updated(&self, held: &mut Held, id: &str) -> Result<(), Refusal> {
        self.reap(held)?;
        self.settled_for(held, id)?;
        let mut record = Self::record(held, id)?;
        open(&record)?;
        if record.state == State::Running {
            return Err(rejected("agents_still_running"));
        }
        let git = self.git(&record.root);
        let branch = Self::landing_of(held, &record.project)?
            .branch
            .unwrap_or_else(|| record.target.clone());
        let target = git.id(&Verb::BranchCommit { branch }).map_err(failed)?;
        if target == record.base {
            return Ok(());
        }
        record.brought = Self::brought_in(&git, &record, &target).map_err(failed)?;
        record.base = target;
        Self::put(held, record)?;
        at("update saved");
        Ok(())
    }

    /// Changes the copy's files and the agent's branch for one update. Inputs: the git, the
    /// agent and the commit brought in. Output: what the record keeps as brought in earlier.
    fn brought_in(
        git: &Git<'_>,
        record: &Record,
        target: &str,
    ) -> Result<Vec<String>, &'static str> {
        let (snapshot, tree) = Self::agent_snapshot(git, record)?;
        let update = Update {
            git,
            record,
            snapshot: &snapshot,
            tree: &tree,
            target,
        };
        let lease = Self::lease(record);
        let tip = tip_of(git, record)?;
        let own = match record.own_branch {
            true => own_branch::head(&lease.path, &record.branch)?,
            false => tip.clone(),
        };
        let merged = update.merged(&own)?;
        let next = update.next(&tip, &merged)?;
        let brought = update.brought(&own)?;
        at("update made");
        if merged != tree {
            in_the_way::clear(git, &lease.path, &tree, &merged, Tracked::FromTree)?;
            git.output(&Verb::SwitchFiles {
                lease: Some(lease),
                from: tree.clone(),
                to: merged.clone(),
            })?;
        }
        at("update files");
        update.moved(tip, next, &merged)?;
        at("update branch");
        Ok(brought)
    }
}
