use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;

use kernel_sandbox::policy::AgentAccess;
use landing::diff::{FileStatus, patch};
use landing::{Lease, RefKind, Verb, Why};
use sdk::generated::agents::{Accepted, ChangeList, ChangedFile, CleanupMode, LandingMode};
use sdk::{LIST_ITEMS_MAX, Refusal};

use super::git::{Git, OwnerIndex};
use super::records::{Record, State};
use super::{AgentCaps, Held, SEQ, discarded_git, failed, now_ms, own_branch, rejected, writer};
use in_the_way::Tracked;

mod in_the_way;

/// The most bytes of the first task line a commit message quotes.
const SUBJECT_BYTES_MAX: usize = 72;

/// Whether an agent's copy is still there to read and change.
fn open(record: &Record) -> Result<(), Refusal> {
    match record.state {
        State::Accepted | State::Discarded => Err(rejected("agents_already_closed")),
        State::Running | State::Stopped | State::Finished => Ok(()),
    }
}

/// The 32 hex digits landing names an agent's refs and reflog lines with, from its id.
fn change_id(id: &str) -> String {
    let digits: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
    let tail = &digits[digits.len().saturating_sub(32)..];
    format!("{tail:0>32}")
}

/// The commit message of an agent's changes: the first line of its task, cut.
pub(super) fn subject(task: &str) -> String {
    let line = task.trim().lines().next().unwrap_or_default();
    let mut end = line.len().min(SUBJECT_BYTES_MAX);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("agent: {}", &line[..end])
}

/// Whether an owner's message may be committed as typed: not blank, at most the bytes git
/// is given, with no hidden character, and not starting with a dash, which the git argument
/// guard refuses.
pub(super) fn may_commit(message: &str) -> Result<(), Refusal> {
    let refused = landing::write::message(message).is_err()
        || ui::hidden_text(message)
        || message.starts_with('-');
    if refused {
        return Err(rejected("agents_commit_message_invalid"));
    }
    Ok(())
}

impl AgentCaps {
    /// Keeps every agent as it is while the caller holds the answer, so project folders can
    /// move. Output: the hold, or none while an agent's work is neither accepted nor
    /// discarded.
    pub(crate) fn all_closed(&self) -> Option<impl Sized + '_> {
        let held = self.held();
        let busy = held.records.all().any(|record| open(record).is_ok());
        (!busy).then_some(held)
    }

    /// Commits everything in a working copy over `parent` without moving any branch.
    /// Inputs: the git, the copy, the parent and the message. Output: the commit and its tree.
    fn snapshot(
        git: &Git<'_>,
        lease: &Lease,
        parent: &str,
        message: String,
    ) -> Result<(String, String), &'static str> {
        git.no_programs(lease)?;
        git.output(&Verb::StageAll {
            lease: lease.clone(),
        })?;
        let tree = git.id(&Verb::WriteTree {
            lease: lease.clone(),
        })?;
        let commit = git.id(&Verb::Commit {
            tree: tree.clone(),
            parents: vec![parent.to_owned()],
            identity: git.owner_identity()?,
            message,
        })?;
        Ok((commit, tree))
    }

    /// The agent's changes as a commit over its base, and that commit's tree.
    pub(super) fn agent_snapshot(
        git: &Git<'_>,
        record: &Record,
    ) -> Result<(String, String), &'static str> {
        Self::snapshot(
            git,
            &Self::lease(record),
            &record.base,
            subject(&record.task),
        )
    }

    /// One page of the files an agent changed since its base.
    pub(super) fn changed(&self, held: &Held, id: &str, after: u32) -> Result<ChangeList, Refusal> {
        let record = Self::record(held, id)?;
        let git = self.git(&record.root);
        let tip = match (&record.accepted, &record.kept) {
            (Some((_, new)), _) => new.clone(),
            (None, Some(kept)) => kept.clone(),
            (None, None) => Self::agent_snapshot(&git, &record).map_err(failed)?.0,
        };
        let from = record
            .accepted
            .as_ref()
            .map_or(&record.base, |(old, _)| old)
            .clone();
        let out = git.output(&Verb::Patch { from, to: tip }).map_err(failed)?;
        let parsed = patch(&out, false).map_err(failed)?;
        let total = parsed.files.len();
        let start = usize::try_from(after).map_err(|_| rejected("agents_after_invalid"))?;
        if start > total {
            return Err(rejected("agents_after_invalid"));
        }
        let files = parsed.files[start..]
            .iter()
            .take(LIST_ITEMS_MAX)
            .map(|file| {
                let path = file.new_path.as_ref().or(file.old_path.as_ref());
                ChangedFile {
                    path: path.map_or_else(String::new, |path| {
                        String::from_utf8_lossy(path).into_owned()
                    }),
                    status: match file.status {
                        FileStatus::Added => "added",
                        FileStatus::Deleted => "deleted",
                        FileStatus::Modified => "modified",
                        FileStatus::Renamed => "renamed",
                        FileStatus::Copied => "copied",
                    }
                    .to_owned(),
                }
            })
            .collect();
        Ok(ChangeList {
            files,
            total: u32::try_from(total).map_err(|_| failed("agents_git_failed"))?,
            cut: out.len() > landing::diff::DIFF_BYTES_MAX,
        })
    }

    /// The commit a branch is on, refused unless the project has that branch checked out.
    fn checked_out(git: &Git<'_>, branch: &str) -> Result<String, &'static str> {
        if git.current_branch()? != branch {
            return Err("agents_target_not_checked_out");
        }
        git.id(&Verb::BranchCommit {
            branch: branch.to_owned(),
        })
    }

    /// Moves the project's files and then its branch from `old` to `new`, keeping the
    /// owner's uncommitted files and refusing, before any file is written, when the change
    /// would overwrite one, ignored files included. A branch that will not move puts the
    /// files back.
    fn land(
        git: &Git<'_>,
        branch: &str,
        old: &str,
        new: &str,
        why: Why,
        id: &str,
    ) -> Result<(), &'static str> {
        let owner = Self::owner_index(git, branch)?;
        let lease = owner.lease();
        git.no_programs(&lease)?;
        git.run(&Verb::Refresh {
            lease: lease.clone(),
        })?;
        in_the_way::clear(git, git.root, old, new, Tracked::OwnersIndex)?;
        let switch = |from: &str, to: &str| Verb::SwitchFiles {
            lease: Some(lease.clone()),
            from: from.to_owned(),
            to: to.to_owned(),
        };
        if git.run(&switch(old, new))?.code != 0 {
            return Err("agents_your_files_in_the_way");
        }
        let moved = git.run(&Verb::MoveBranch {
            branch: branch.to_owned(),
            new: new.to_owned(),
            old: old.to_owned(),
            why,
            id: change_id(id),
            identity: git.owner_identity()?,
        })?;
        if moved.code != 0 {
            git.output(&switch(new, old))?;
            return Err("agents_branch_moved");
        }
        owner.install()
    }

    /// Moves a branch's files and ref from `old` to `new` when the project has it checked
    /// out, else only the ref, which leaves every file as it is. A branch another working
    /// copy has checked out is not moved.
    fn place(
        git: &Git<'_>,
        branch: &str,
        old: &str,
        new: &str,
        why: Why,
        id: &str,
    ) -> Result<(), &'static str> {
        if git.current_branch().ok().as_deref() == Some(branch) {
            return Self::land(git, branch, old, new, why, id);
        }
        let copies = landing::listing(&git.output(&Verb::List)?)?;
        if copies
            .iter()
            .any(|copy| copy.branch.as_deref() == Some(branch))
        {
            return Err("agents_target_checked_out_elsewhere");
        }
        let moved = git.run(&Verb::MoveBranch {
            branch: branch.to_owned(),
            new: new.to_owned(),
            old: old.to_owned(),
            why,
            id: change_id(id),
            identity: git.owner_identity()?,
        })?;
        if moved.code != 0 {
            return Err("agents_branch_moved");
        }
        Ok(())
    }

    /// The commit a branch is on. A chosen branch need not be checked out; the branch the
    /// agent started from must be.
    fn tip(git: &Git<'_>, branch: &str, chosen: bool) -> Result<String, &'static str> {
        if !chosen {
            return Self::checked_out(git, branch);
        }
        git.id(&Verb::BranchCommit {
            branch: branch.to_owned(),
        })
        .map_err(|_| "agents_landing_branch_gone")
    }

    /// The owner's index under a name no other change of this host has.
    fn owner_index(git: &Git<'_>, branch: &str) -> Result<OwnerIndex, &'static str> {
        let name = format!(
            "crazyagent-owner-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        OwnerIndex::take(git.root, &name, branch)
    }

    /// Merges `theirs` into `ours` over `base`. Output: the merged tree.
    fn merge(
        git: &Git<'_>,
        base: &str,
        ours: &str,
        theirs: &str,
        conflict: &'static str,
    ) -> Result<String, &'static str> {
        let ran = git.run(&Verb::MergeTree {
            base: base.to_owned(),
            ours: ours.to_owned(),
            theirs: theirs.to_owned(),
        })?;
        let merged = landing::write::merged(&ran.out, ran.code)?;
        if merged.conflict {
            return Err(conflict);
        }
        Ok(merged.tree.to_owned())
    }

    /// Stops an agent and puts its changes on the project's chosen branch, else the one it
    /// started from, as the chosen kind of commit with `message` as typed, refused unless
    /// they are the tree `shown`, the one the owner's diff was read at.
    pub(super) fn accepted(
        &self,
        held: &mut Held,
        id: &str,
        shown: &str,
        message: &str,
    ) -> Result<Accepted, Refusal> {
        open(&Self::record(held, id)?)?;
        self.halt_for(held, id, None)?;
        let mut record = Self::record(held, id)?;
        let git = self.git(&record.root);
        let (snapshot, tree) = Self::agent_snapshot(&git, &record).map_err(failed)?;
        super::diff::shown_whole(&git, &record.base, &snapshot, &tree, shown).map_err(failed)?;
        let unchanged = git
            .output(&Verb::Patch {
                from: record.base.clone(),
                to: snapshot.clone(),
            })
            .map_err(failed)?
            .is_empty();
        if unchanged {
            return Err(rejected("agents_nothing_to_accept"));
        }
        let landing = Self::landing_of(held, &record.project)?;
        let chosen = landing.branch.is_some();
        let target = landing.branch.unwrap_or_else(|| record.target.clone());
        let old = Self::tip(&git, &target, chosen).map_err(failed)?;
        let agent_tree = tree.clone();
        let tree = if old == record.base {
            tree
        } else {
            Self::merge(
                &git,
                &record.base,
                &old,
                &snapshot,
                "agents_accept_conflict",
            )
            .map_err(failed)?
        };
        let mut parents = vec![old.clone()];
        let mut kept = snapshot.clone();
        if landing.mode == LandingMode::Merge {
            kept = Self::own_commits(&git, &record, &old, &snapshot, agent_tree).map_err(failed)?;
            parents.push(kept.clone());
        }
        let new = git
            .id(&Verb::Commit {
                tree,
                parents,
                identity: git.owner_identity().map_err(failed)?,
                message: message.to_owned(),
            })
            .map_err(failed)?;
        Self::place(&git, &target, &old, &new, Why::Accept, id).map_err(failed)?;
        record.state = State::Accepted;
        record.kept = Some(kept);
        record.landed_on = chosen.then_some(target);
        record.accepted = Some((old, new.clone()));
        record.accepted_at_ms = now_ms();
        Self::put(held, record.clone())?;
        if Self::cleanup_settings(held).mode == CleanupMode::OnceLanded {
            self.remove_copy(&record).map_err(failed)?;
            super::kept::forget(self.layout.state_root(), &record.id);
        }
        Ok(Accepted { commit: new })
    }

    /// Takes an accepted commit off the target branch while the branch is still on it, and
    /// leaves the agent's changes in its copy.
    pub(super) fn undone(&self, held: &mut Held, id: &str) -> Result<(), Refusal> {
        let mut record = Self::record(held, id)?;
        let Some((old, new)) = record.accepted.clone() else {
            return Err(rejected("agents_nothing_to_undo"));
        };
        let git = self.git(&record.root);
        let chosen = record.landed_on.is_some();
        let target = record.landed_on.clone().unwrap_or(record.target.clone());
        let now = Self::tip(&git, &target, chosen).map_err(failed)?;
        if now != new {
            return Err(failed("agents_branch_moved"));
        }
        Self::place(&git, &target, &new, &old, Why::Undo, id).map_err(failed)?;
        record.accepted = None;
        record.landed_on = None;
        if Self::worktree(&record).exists() {
            record.kept = None;
            record.state = State::Stopped;
        } else {
            let kept = record
                .kept
                .clone()
                .ok_or_else(|| failed("agents_changes_lost"))?;
            git.output(&Verb::KeepRef {
                kind: RefKind::Discarded,
                id: change_id(id),
                new: kept,
            })
            .map_err(failed)?;
            record.state = State::Discarded;
        }
        Self::put(held, record)
    }

    /// Stops an agent, keeps its changes under a ref of its own and removes its copy,
    /// refused unless they are the tree `shown`, the one the caller's diff was read at.
    pub(super) fn discarded(&self, held: &mut Held, id: &str, shown: &str) -> Result<(), Refusal> {
        open(&Self::record(held, id)?)?;
        self.halt_for(held, id, None)?;
        let mut record = Self::record(held, id)?;
        let git = self.git(&record.root);
        let (snapshot, tree) = Self::agent_snapshot(&git, &record).map_err(failed)?;
        if tree != shown {
            return Err(failed("agents_changes_moved"));
        }
        git.output(&Verb::KeepRef {
            kind: RefKind::Discarded,
            id: change_id(id),
            new: snapshot.clone(),
        })
        .map_err(failed)?;
        record.state = State::Discarded;
        record.kept = Some(snapshot);
        if record.own_branch {
            discarded_git::keep(&record, &Self::worktree(&record)).map_err(failed)?;
        }
        Self::put(held, record.clone())?;
        self.remove_copy(&record).map_err(failed)
    }

    /// Removes an agent's worktree, its admin folder and its branch. Each folder must be
    /// the real folder at its own path, so a link removes nothing outside the project.
    pub(super) fn remove_copy(&self, record: &Record) -> Result<(), &'static str> {
        let lease = Self::lease(record);
        for folder in [&lease.path, &lease.gitdir] {
            remove_real_folder(folder)?;
        }
        let git = self.git(&record.root);
        let branch = git.run(&Verb::BranchCommit {
            branch: record.branch.clone(),
        })?;
        if branch.code == 0 {
            let old = git.id(&Verb::BranchCommit {
                branch: record.branch.clone(),
            })?;
            git.output(&Verb::DropBranch {
                branch: record.branch.clone(),
                old,
            })?;
        }
        Ok(())
    }

    /// Makes a discarded agent's copy again with its changes in it.
    pub(super) fn restored(&self, held: &mut Held, id: &str) -> Result<(), Refusal> {
        let mut record = Self::record(held, id)?;
        let (State::Discarded, Some(kept)) = (record.state, record.kept.clone()) else {
            return Err(rejected("agents_nothing_to_restore"));
        };
        let git = self.git(&record.root);
        git.worktrees_folder().map_err(failed)?;
        self.checkout(&record, &Self::worktree(&record))
            .map_err(failed)?;
        let lease = Self::lease(&record);
        in_the_way::clear(&git, &lease.path, &record.base, &kept, Tracked::FromTree)
            .map_err(failed)?;
        git.output(&Verb::SwitchFiles {
            lease: Some(lease),
            from: record.base.clone(),
            to: kept.clone(),
        })
        .map_err(failed)?;
        if record.own_branch {
            self.own_git_again(&record).map_err(failed)?;
        }
        git.output(&Verb::DropRef {
            kind: RefKind::Discarded,
            id: change_id(id),
            old: kept,
        })
        .map_err(failed)?;
        record.state = State::Stopped;
        record.kept = None;
        record.writer = record
            .writer
            .begun(AgentAccess::Sandboxed, writer::boot())
            .ended(true);
        Self::put(held, record)
    }

    /// Gives a restored own-branch copy its git folder: the one set aside when it was
    /// discarded, else a new one at the agent's base.
    fn own_git_again(&self, record: &Record) -> Result<(), &'static str> {
        let copy = Self::worktree(record);
        if discarded_git::give_back(record, &copy)? {
            return Ok(());
        }
        own_branch::give(
            &record.root,
            &copy,
            &Self::lease(record).gitdir,
            &record.branch,
            &record.base,
        )
    }

    /// Merges the target branch's newer commits into a stopped agent's copy.
    pub(super) fn updated(&self, held: &mut Held, id: &str) -> Result<(), Refusal> {
        self.reap(held)?;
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
        let (snapshot, tree) = Self::agent_snapshot(&git, &record).map_err(failed)?;
        let merged = Self::merge(
            &git,
            &record.base,
            &snapshot,
            &target,
            "agents_update_conflict",
        )
        .map_err(failed)?;
        let lease = Self::lease(&record);
        in_the_way::clear(&git, &lease.path, &tree, &merged, Tracked::FromTree).map_err(failed)?;
        git.output(&Verb::SwitchFiles {
            lease: Some(lease),
            from: tree,
            to: merged,
        })
        .map_err(failed)?;
        git.output(&Verb::MoveBranch {
            branch: record.branch.clone(),
            new: target.clone(),
            old: record.base.clone(),
            why: Why::Reset,
            id: change_id(id),
            identity: landing::engine_identity(),
        })
        .map_err(failed)?;
        record.base = target;
        Self::put(held, record)
    }

    /// Commits the owner's uncommitted files on the branch the project is on.
    pub(super) fn owner_committed(
        &self,
        root: &Path,
        message: String,
    ) -> Result<Accepted, Refusal> {
        let git = self.git(root);
        git.worktrees_folder().map_err(failed)?;
        let branch = git.current_branch().map_err(failed)?;
        let head = git.id(&Verb::Head).map_err(failed)?;
        let owner = Self::owner_index(&git, &branch).map_err(failed)?;
        let (commit, _) = Self::snapshot(&git, &owner.lease(), &head, message).map_err(failed)?;
        let unchanged = git
            .output(&Verb::Patch {
                from: head.clone(),
                to: commit.clone(),
            })
            .map_err(failed)?
            .is_empty();
        if unchanged {
            return Err(rejected("agents_nothing_to_commit"));
        }
        git.output(&Verb::MoveBranch {
            branch,
            new: commit.clone(),
            old: head,
            why: Why::CommitFirst,
            id: change_id("owner"),
            identity: git.owner_identity().map_err(failed)?,
        })
        .map_err(failed)?;
        owner.install().map_err(failed)?;
        Ok(Accepted { commit })
    }
}

/// Removes a folder that is a real folder at exactly its path; an absent one is done.
pub(super) fn remove_real_folder(folder: &Path) -> Result<(), &'static str> {
    const UNSAFE: &str = "agents_project_folder_unsafe";
    if fs::symlink_metadata(folder).is_err() {
        return Ok(());
    }
    if kernel_sandbox::paths::canonical(folder).map_err(|_| UNSAFE)? != folder {
        return Err(UNSAFE);
    }
    fs::remove_dir_all(folder).map_err(|_| "agents_copy_remove_failed")
}

#[cfg(test)]
#[path = "land/in_the_way_tests.rs"]
mod in_the_way_tests;
