use std::path::Path;
use std::time::{Duration, Instant};

use kernel_sandbox::policy::AgentAccess;
use landing::{Lease, RefKind, Verb, Why};
use sdk::Refusal;
use sdk::generated::agents::{Accepted, CleanupMode, Landing, LandingMode};

use super::activity::{self, Told};
use super::aside::late::Since;
use super::diff::{Read, may_land};
use super::git::{Git, OwnerIndex, unstarted};
use super::project_move::Terminals;
use super::records::{Record, Removal, State};
use super::turn::Turn;
use super::{AgentCaps, Held, discarded_git, failed, now_ms, own_branch, rejected, writer};
use ignored::{Ignored, NOT_KEPT};
use in_the_way::Tracked;
use large::Rest;
use list::{List, Noted};
use lost::{Lost, told};
use settle::{INDEX_LEFT, Move, UNSETTLED, advanced, of_time};
use steps::at;

pub(super) mod ignored;
mod in_the_way;
pub(super) mod large;
mod left_lock;
pub(super) mod links;
pub(super) mod list;
pub(super) mod lost;
mod outside_merges;
pub(super) mod removal;
pub(super) mod settle;
mod shared;
pub(super) mod steps;
pub(super) mod swap;
pub(super) mod update;
pub(super) mod way;

/// The most bytes of the first task line a commit message quotes.
const SUBJECT_BYTES_MAX: usize = 72;
/// The longest the git runs of the check before a stop take together, so that the other agents
/// are not held up for long.
pub(super) const CHECK_WITHIN: Duration = Duration::from_secs(5);

/// Whether an agent's copy is still there to read and change.
fn open(record: &Record) -> Result<(), Refusal> {
    match record.state {
        State::Accepted | State::Discarded => Err(rejected("agents_already_closed")),
        State::Running | State::Stopped | State::Finished => Ok(()),
    }
}

/// Refuses to call a change done as asked while the project's index is an older one.
fn up_to_date(indexed: bool) -> Result<(), Refusal> {
    indexed.then_some(()).ok_or_else(|| failed(INDEX_LEFT))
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
fn may_commit(message: &str) -> Result<(), Refusal> {
    let refused = landing::write::message(message).is_err()
        || ui::hidden_text(message)
        || message.starts_with('-');
    if refused {
        return Err(rejected("agents_commit_message_invalid"));
    }
    Ok(())
}

/// The refusal of a tree that is not the copy's, and that refusal once it cost the agent its run.
const MOVED: &str = "agents_changes_moved";
const MOVED_STOPPED: &str = "agents_changes_moved_after_stop";
/// The refusal of a running agent's copy that could not be told in time or holds no one tree.
const UNCHECKED: &str = "agents_changes_unchecked";

/// The refusal of changes that do not fit the branch they go to as the owner's diff shows them.
const CONFLICT: &str = "agents_accept_conflict";

/// Changes that are on their branch.
pub(super) struct Landed {
    commit: String,
    /// Whether the project's index is up to them.
    indexed: bool,
    /// The agent whose copy is to be deleted and the tree of its files.
    goes: Option<(Record, String)>,
}

/// The commit an accept puts on a branch.
struct Made {
    /// The agent's record once it is there.
    record: Record,
    target: String,
    /// The commit the branch is on, and the one that is made.
    old: String,
    new: String,
    checked_out: Vec<Vec<u8>>,
    beside: Vec<Vec<u8>>,
}

/// An agent's copy as it was read and looked through while every other agent went on.
struct Looked {
    /// The agent's last commit, as [`AgentCaps::shared_head`] gives it.
    head: Option<String>,
    /// The commit of its changes, and that commit's tree.
    snapshot: String,
    tree: String,
    /// The folders in it whose files and commits an accept does not take.
    checked_out: Vec<Vec<u8>>,
    /// The folders in it whose files it takes, but not the repositories there.
    beside: Vec<Vec<u8>>,
}

impl AgentCaps {
    /// Stops an agent and accepts its changes as [`AgentCaps::accepted`] does, then deletes its copy
    /// when the owner chose that. The copy is read, looked through and deleted while every other
    /// agent goes on. One that is not the tree `shown` is refused.
    pub(super) fn accept_of(
        &self,
        id: &str,
        shown: &str,
        message: &str,
        read: Read,
    ) -> Result<Accepted, Refusal> {
        may_commit(message)?;
        let (mut held, still) = self.change_of(id)?;
        held.decides_on(id);
        drop(still);
        self.settled_for(&mut held, id)?;
        let now = Self::record(&held, id)?;
        open(&now)?;
        self.git(&now.root).may_write().map_err(failed)?;
        let moved = self.halt_shown(&mut held, id, shown)?;
        let record = Self::record(&held, id)?;
        let root = record.root.clone();
        let git = self.git(&root);
        let looked = held.apart(|| {
            at("copy apart");
            let looked = self.looked(&git, &record, shown, read, moved)?;
            at("copy looked through");
            drop(self.reads.changing(Some(id))?);
            if !Self::still_as(&git, &record, &looked).map_err(failed)? {
                return Err(failed(moved));
            }
            Ok(looked)
        })?;
        let landed = self.accepted(&mut held, record, &git, looked, message)?;
        if let Some((record, tree)) = landed.goes {
            self.clean_up(&mut held, record, &tree);
        }
        up_to_date(landed.indexed)?;
        let commit = landed.commit;
        Ok(Accepted { commit })
    }

    /// Reads a stopped agent's copy for an accept and looks through what git does not read of it.
    /// Inputs: the git, the record, the tree the owner's diff was read at, how, and what another tree
    /// is refused with. Output: what was read, or the refusal, which Activity explains when git holds a
    /// link in place of a folder that would be left behind.
    fn looked(
        &self,
        git: &Git<'_>,
        record: &Record,
        shown: &str,
        read: Read,
        moved: &'static str,
    ) -> Result<Looked, Refusal> {
        let head = Self::shared_head(git, record).map_err(failed)?;
        let began = Instant::now();
        let made = Self::snapshot_over(git, record, head.as_deref());
        let left = git.limits.copy_within.saturating_sub(began.elapsed());
        let (snapshot, tree) = made.map_err(|code| self.unread_by_read(record, code))?;
        may_land(git, &record.base, &snapshot, &tree, shown, read)
            .map_err(|code| failed(if code == MOVED { moved } else { code }))?;
        let behind = git.within(left, || links::behind(git, record, &tree));
        let behind = behind.map_err(failed)?;
        if !behind.left.is_empty() {
            let told = Told::Behind(&behind.left);
            activity::tell(self.layout.state_root(), record, told, now_ms());
            return Err(failed(links::LEAVES));
        }
        Ok(Looked {
            head,
            snapshot,
            tree,
            checked_out: behind.checked_out,
            beside: behind.beside,
        })
    }

    /// Whether a copy is as it was looked through, told by its files and last commit with a fixed
    /// number of git runs. Output: the answer, or the failure of a copy git cannot read in time.
    fn still_as(git: &Git<'_>, record: &Record, looked: &Looked) -> Result<bool, &'static str> {
        let tree = git.within(git.limits.copy_within, || {
            large::staged_again(git, record, b"")
        });
        let tree = tree.map_err(|code| if git.cut() { large::UNREAD } else { code })?;
        Ok(tree == looked.tree && Self::shared_head(git, record)? == looked.head)
    }

    /// Refuses a running agent's copy that does not hold the tree `shown`, within
    /// `check_within`: with [`MOVED`] when it holds one other tree, else with [`UNCHECKED`].
    fn holds_shown(&self, record: &Record, shown: &str) -> Result<(), Refusal> {
        let git = self
            .git(&record.root)
            .until(Instant::now() + self.check_within);
        let staged = || {
            large::staged_again(&git, record, b"")
                .map_err(|code| failed(if git.cut() { UNCHECKED } else { code }))
        };
        let tree = staged()?;
        if tree == shown {
            return Ok(());
        }
        at("checking");
        Err(failed(if staged()? == tree { MOVED } else { UNCHECKED }))
    }

    /// Stops the agent of a change the owner read at the tree `shown`. A running one is
    /// checked first and goes on running when refused. Output: the code a tree that differs
    /// after the stop is refused with.
    fn halt_shown(
        &self,
        held: &mut Turn<'_>,
        id: &str,
        shown: &str,
    ) -> Result<&'static str, Refusal> {
        self.reap(held)?;
        let record = Self::record(held, id)?;
        let running = record.state == State::Running;
        if running {
            held.apart(|| self.holds_shown(&record, shown))?;
            at("stopping");
        }
        self.halt_for(held, id, None)?;
        self.unlocked(held, &Self::record(held, id)?);
        Ok(if running { MOVED_STOPPED } else { MOVED })
    }

    /// Keeps every agent as it is and every new shell from opening while the caller holds the
    /// answer, so project folders can move. Output: the hold.
    ///
    /// # Errors
    ///
    /// `home_move_agents_open` while an agent's work is neither accepted nor discarded,
    /// `home_move_trashing` while a project's folder may be on its way to the Trash,
    /// `home_move_terminals_open` while a project's shell is open, and
    /// `projects_terminals_unended` while something an earlier host's shell started may still run.
    pub(crate) fn all_closed(&self) -> Result<impl Sized + '_, &'static str> {
        const AGENTS: &str = "home_move_agents_open";
        let mut held = self.held();
        let still = held
            .apart(|| self.reads.changing(None))
            .map_err(|_| AGENTS)?;
        if held.records.all().any(|record| open(record).is_ok()) || self.unsettled() {
            return Err(AGENTS);
        }
        if self.trashing.has_any() {
            return Err("home_move_trashing");
        }
        match self.terminals_left(&mut held, None) {
            Some(Terminals::Open) => Err("home_move_terminals_open"),
            Some(Terminals::Unended) => Err("projects_terminals_unended"),
            None => Ok((still, held)),
        }
    }

    /// Commits everything in a working copy over `parent` without moving any branch.
    /// Inputs: the git, the copy, the parent and the message. Output: the commit and its tree.
    fn snapshot(
        git: &Git<'_>,
        lease: &Lease,
        parent: &str,
        message: String,
    ) -> Result<(String, String), &'static str> {
        let tree = Self::staged(git, lease)?;
        let commit = Self::committed(git, tree.clone(), parent, message)?;
        Ok((commit, tree))
    }

    /// Commits a tree over `parent` as the owner without moving any branch. Output: the commit.
    fn committed(
        git: &Git<'_>,
        tree: String,
        parent: &str,
        message: String,
    ) -> Result<String, &'static str> {
        git.id(&Verb::Commit {
            tree,
            parents: vec![parent.to_owned()],
            identity: git.owner_identity()?,
            message,
        })
    }

    /// Stages everything in a working copy. Inputs: the git and the copy. Output: the tree, or
    /// the failure, [`large::UNREAD`] when git did not read the copy whole and
    /// [`left_lock::LOCKED`] when another git held its index.
    pub(super) fn staged(git: &Git<'_>, lease: &Lease) -> Result<String, &'static str> {
        let staged = || {
            git.no_programs(lease)?;
            git.stage_all(lease)?;
            git.id(&Verb::WriteTree {
                lease: lease.clone(),
            })
        };
        staged().map_err(|code| large::of_index(git, code))
    }

    /// Stages everything in an agent's copy as [`AgentCaps::staged`] does, the files of what is a
    /// repository no more too.
    pub(super) fn staged_copy(git: &Git<'_>, record: &Record) -> Result<String, &'static str> {
        large::staged_with(git, record, b"")
    }

    /// The agent's last commit in a copy that shares the project's git folder, which git is asked
    /// for where no file says it plainly. Output: it, none for a copy with a git folder of its own
    /// or an agent without a branch, or the failure when git cannot tell.
    fn shared_head(git: &Git<'_>, record: &Record) -> Result<Option<String>, &'static str> {
        if record.own_branch {
            return Ok(None);
        }
        if let Some(tip) = own_branch::tip(&record.root.join(".git"), &record.branch) {
            return Ok(Some(tip));
        }
        let branch = record.branch.clone();
        let named = git.output(&Verb::BranchRefs {
            branch: branch.clone(),
        })?;
        if named.is_empty() {
            return Ok(None);
        }
        git.id(&Verb::BranchCommit { branch }).map(Some)
    }

    /// The agent's changes as a commit over its last one, or over its base where that is not in
    /// the project's git folder, and that commit's tree. Output: both, or the failure, which is
    /// [`large::UNREAD`] for a copy git did not read whole within its `copy_within`.
    pub(super) fn agent_snapshot(
        git: &Git<'_>,
        record: &Record,
    ) -> Result<(String, String), &'static str> {
        let head = Self::shared_head(git, record)?;
        Self::snapshot_over(git, record, head.as_deref())
    }

    /// The agent's changes as [`AgentCaps::agent_snapshot`] gives them, over a commit already read.
    fn snapshot_over(
        git: &Git<'_>,
        record: &Record,
        head: Option<&str>,
    ) -> Result<(String, String), &'static str> {
        let over = head.unwrap_or(&record.base);
        let made = git.within(git.limits.copy_within, || {
            let tree = Self::staged_copy(git, record)?;
            let commit = Self::committed(git, tree.clone(), over, subject(&record.task))?;
            Ok((commit, tree))
        });
        made.map_err(|code| if git.cut() { large::UNREAD } else { code })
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

    /// Settles what an earlier change left of the project an agent is in.
    fn settled_for(&self, held: &mut Turn<'_>, id: &str) -> Result<(), Refusal> {
        let record = Self::record(held, id)?;
        self.unlocked(held, &record);
        self.settled(held, Some(&record.root))
    }

    /// The commit a branch is on. A chosen branch need not be checked out; the branch the
    /// agent started from must be. Output: the commit, and its tree when that is known.
    fn tip(
        git: &Git<'_>,
        branch: &str,
        chosen: bool,
    ) -> Result<(String, Option<String>), &'static str> {
        if let Some(tip) = git.branch_tip(branch)
            && (chosen || tip.checked_out)
        {
            return Ok((tip.commit, Some(tip.tree)));
        }
        if !chosen {
            return Ok((Self::checked_out(git, branch)?, None));
        }
        let commit = git.id(&Verb::BranchCommit {
            branch: branch.to_owned(),
        });
        Ok((commit.map_err(|_| "agents_landing_branch_gone")?, None))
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

    /// Puts a stopped agent's changes on the project's chosen branch, else the one it started from,
    /// as the chosen kind of commit with `message` as typed, refused when the agent merged work the
    /// project does not have, which Activity names, or when it decided on lines of the branch the
    /// diff does not show ([`CONFLICT`]). Every agent can be looked at meanwhile.
    /// A copy that was written to since it was read, that has a submodule checked out, or that holds
    /// a repository beside the files it takes, is not removed.
    fn accepted(
        &self,
        held: &mut Turn<'_>,
        record: Record,
        git: &Git<'_>,
        looked: Looked,
        message: &str,
    ) -> Result<Landed, Refusal> {
        let landing = Self::landing_of(held, &record.project);
        let copied = looked.tree.clone();
        let made = held.apart(|| self.committed_on(git, record, landing, looked, message));
        let Made {
            record,
            target,
            old,
            new,
            checked_out,
            beside,
        } = made?;
        let to = Move {
            branch: &target,
            old: &old,
            new: &new,
            why: Why::Accept,
        };
        let indexed = self.landed(held, git, &to, record.clone())?;
        let left = [Told::LeftOut(&checked_out), Told::Beside(&beside)];
        for (told, folders) in left.into_iter().zip([&checked_out, &beside]) {
            if !folders.is_empty() {
                activity::tell(self.layout.state_root(), &record, told, now_ms());
            }
        }
        let once = Self::cleanup_settings(held).mode == CleanupMode::OnceLanded;
        Ok(Landed {
            commit: new,
            indexed,
            goes: (once && !record.copy_changed).then_some((record, copied)),
        })
    }

    /// Makes the commit that puts a stopped agent's changes on a branch, without moving any. Inputs:
    /// the git, the record, the project's landing settings, the copy as it was read and the message.
    /// Output: the commit with the record as it is once the branch has moved, or the refusal.
    fn committed_on(
        &self,
        git: &Git<'_>,
        mut record: Record,
        landing: Result<Landing, Refusal>,
        looked: Looked,
        message: &str,
    ) -> Result<Made, Refusal> {
        let Looked {
            head,
            snapshot,
            tree,
            checked_out,
            beside,
        } = looked;
        let to = landing.map(|landing| {
            let chosen = landing.branch.is_some();
            let target = landing.branch.unwrap_or_else(|| record.target.clone());
            let tip = Self::tip(git, &target, chosen);
            (landing.mode, chosen, target, tip)
        });
        let base = match &to {
            Ok((.., Ok((old, Some(tree))))) if *old == record.base => tree.clone(),
            _ => git.tree_of(&record.base).map_err(failed)?,
        };
        if base == tree {
            return Err(rejected("agents_nothing_to_accept"));
        }
        let (mode, chosen, target, tip) = to?;
        let (old, _) = tip.map_err(failed)?;
        record.copy_changed = !checked_out.is_empty() || !beside.is_empty();
        let mut kept = snapshot.clone();
        let mut own = None;
        if mode == LandingMode::Merge {
            let commits = Self::own_commits(git, &record, &old, tree.clone());
            let (head, over) = commits.map_err(failed)?;
            own = Some(head);
            kept = over;
        }
        let merged = outside_merges::outside(git, &record, &old, own.as_deref());
        let merged = merged.map_err(failed)?;
        if !merged.is_empty() {
            let told = Told::Merged(&merged);
            activity::tell(self.layout.state_root(), &record, told, now_ms());
            return Err(failed(outside_merges::MERGED));
        }
        let tree = if old == record.base {
            tree
        } else {
            let over = shared::for_accept(git, &record, &old);
            over.and_then(|over| shared::merged(git, &over, &old, &snapshot, CONFLICT))
                .map_err(failed)?
        };
        let mut parents = vec![old.clone()];
        if mode == LandingMode::Merge {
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
        record.state = State::Accepted;
        record.kept = Some(kept);
        record.kept_head = head;
        record.landed_on = chosen.then(|| target.clone());
        record.accepted = Some((old.clone(), new.clone()));
        record.accepted_at_ms = now_ms();
        Ok(Made {
            record,
            target,
            old,
            new,
            checked_out,
            beside,
        })
    }

    /// Takes an accepted commit off the target branch while the branch is still on it, and
    /// leaves the agent's changes in its copy. Every other agent can be looked at meanwhile.
    pub(super) fn undone(&self, id: &str) -> Result<(), Refusal> {
        let (mut held, still) = self.change_of(id)?;
        self.stays(&Self::record(&held, id)?.project)?;
        held.reopens(id);
        drop(still);
        self.settled_for(&mut held, id)?;
        let mut record = Self::record(&held, id)?;
        let Some((old, new)) = record.accepted.clone() else {
            return Err(rejected("agents_nothing_to_undo"));
        };
        let root = record.root.clone();
        let git = self.git(&root);
        let target = record.landed_on.clone().unwrap_or(record.target.clone());
        held.apart(|| Self::before_undo(&git, &mut record, &target, &new))?;
        let to = Move {
            branch: &target,
            old: &new,
            new: &old,
            why: Why::Undo,
        };
        up_to_date(self.landed(&mut held, &git, &to, record)?)
    }

    /// Looks whether an accepted commit can be taken off its branch, which starts no git while the
    /// agent's copy cannot be looked at. Inputs: the git, the agent's
    /// record, which is changed to what it is once that is done, the branch and the commit.
    fn before_undo(
        git: &Git<'_>,
        record: &mut Record,
        target: &str,
        new: &str,
    ) -> Result<(), Refusal> {
        let copy = Self::worktree(record);
        let there = copy.try_exists();
        let there = there.map_err(|_| failed("agents_copy_unreadable"))?;
        let (now, _) = Self::tip(git, target, record.landed_on.is_some()).map_err(failed)?;
        if now != new {
            return Err(failed("agents_branch_moved"));
        }
        record.accepted = None;
        record.landed_on = None;
        if there && record.removal == Removal::None {
            if record.own_branch {
                discarded_git::keep_whole(record, &copy).map_err(failed)?;
            }
            record.kept = None;
            record.kept_head = None;
            record.state = State::Stopped;
        } else {
            if record.kept.is_none() {
                return Err(failed("agents_changes_lost"));
            }
            record.state = State::Discarded;
        }
        Ok(())
    }

    /// Stops an agent that may be discarded, as [`AgentCaps::halt_shown`] does.
    fn may_discard(
        &self,
        held: &mut Turn<'_>,
        id: &str,
        shown: &str,
    ) -> Result<&'static str, Refusal> {
        self.settled_for(held, id)?;
        let now = Self::record(held, id)?;
        open(&now)?;
        self.git(&now.root).may_write().map_err(failed)?;
        self.halt_shown(held, id, shown)
    }

    /// Refuses a discard that loses something, unless the owner read just that. What is lost is held
    /// for the owner to read, and no longer once nothing is refused. Inputs: what is held, the agent,
    /// what is lost and the lines the owner read.
    fn may_lose(
        held: &mut Held,
        id: &str,
        lost: &Lost,
        without: Option<&[String]>,
    ) -> Result<(), Refusal> {
        let none = Lost::new();
        let known = held.unkept.get(id).unwrap_or(&none);
        let read = without.is_some_and(|files| files == told(known));
        if !lost.is_empty() && !(read && lost.is_subset(known)) {
            held.unkept.insert(id.to_owned(), lost.clone());
            return Err(failed(NOT_KEPT));
        }
        held.unkept.remove(id);
        Ok(())
    }

    /// Discards a stopped agent whose changes were read and whose ignored files are aside. Inputs:
    /// the turn, the agent, what is kept of the changes and up to when the files and the folders of the
    /// copy were read. Output: the record, saved, whose copy the caller deletes, or the refusal, after
    /// which the caller puts the files outside the copy back.
    fn discard_rest(
        &self,
        held: &mut Turn<'_>,
        id: &str,
        rest: &Rest,
        read: Since,
    ) -> Result<Record, Refusal> {
        let mut record = Self::record(held, id)?;
        let root = record.root.clone();
        let git = self.git(&root);
        record.state = State::Discarded;
        record.removal = Removal::Going;
        record.removal_ms = read.folders;
        record.read_ms = read.files;
        record.kept = Some(rest.snapshot.clone());
        record.kept_head = rest.head.clone();
        let copy = Self::worktree(&record);
        let kept = held.apart(|| {
            git.output(&Verb::KeepRef {
                kind: RefKind::Discarded,
                id: change_id(id),
                new: rest.snapshot.clone(),
            })?;
            match record.own_branch {
                true => discarded_git::keep(&record, &copy, &self.leaving),
                false => Ok(()),
            }
        });
        let saved = kept
            .map_err(failed)
            .and_then(|()| Self::put(held, record.clone()));
        saved.inspect_err(|_| {
            held.apart(|| discarded_git::back_if_missing(&record, &copy));
        })?;
        Ok(record)
    }

    /// Makes a discarded agent's copy again with its changes in it, on its last commit. Inputs: the git,
    /// the record, still discarded, and the commit of the changes.
    fn copy_again(&self, git: &Git<'_>, record: &Record, kept: &str) -> Result<(), &'static str> {
        Self::checkout(git, record, &Self::worktree(record))?;
        at("copy begun");
        let lease = Self::lease(record);
        in_the_way::clear(git, &lease.path, &record.base, kept, Tracked::FromTree)?;
        git.output(&Verb::SwitchFiles {
            lease: Some(lease),
            from: record.base.clone(),
            to: kept.to_owned(),
        })?;
        if record.own_branch {
            self.own_git_again(record)?;
        } else if let Some(head) = record
            .kept_head
            .as_ref()
            .filter(|head| **head != record.base)
        {
            git.output(&Verb::MoveBranch {
                branch: record.branch.clone(),
                new: head.clone(),
                old: record.base.clone(),
                why: Why::Reset,
                id: change_id(&record.id),
                identity: landing::engine_identity(),
            })?;
        }
        at("copy made");
        Ok(())
    }

    /// Makes a discarded agent's copy again with its changes and its ignored files in it, while
    /// every other agent can be looked at. The record says so before the first ignored file is moved,
    /// so a stop leaves the agent either discarded, with all of them aside, or open, with the rest
    /// moved at the next start. What an earlier try left of the copy is removed first, after which the
    /// record says that no deletion goes on, so that no other one takes the copy that is made. A copy
    /// that is not made within `change_within` is refused. Activity names the folder of files whose
    /// place is taken.
    pub(super) fn restored(&self, id: &str) -> Result<(), Refusal> {
        let (mut held, still) = self.change_of(id)?;
        self.stays(&Self::record(&held, id)?.project)?;
        held.reopens(id);
        drop(still);
        self.settled_for(&mut held, id)?;
        let mut record = Self::record(&held, id)?;
        let (State::Discarded, Some(kept)) = (record.state, record.kept.clone()) else {
            return Err(rejected("agents_nothing_to_restore"));
        };
        let root = record.root.clone();
        let git = self.git(&root);
        Self::room(&held, &root)?;
        let copy = Self::worktree(&record);
        let removed = held.apart(|| {
            git.worktrees_folder().map_err(failed)?;
            if record.own_branch {
                discarded_git::keep_left(&record, &copy, &self.leaving).map_err(failed)?;
            }
            Ok(self.remove_copy(&record))
        })?;
        if let Err(code) = removed {
            if record.removal == Removal::Going && !unstarted(code) {
                Self::noted_removal(&mut held, id, Removal::Failed);
            }
            return Err(failed(code));
        }
        if record.removal != Removal::None {
            record.removal = Removal::None;
            Self::put(&mut held, record.clone())?;
        }
        let ignored = held.apart(|| {
            let within = git.limits.change_within;
            git.within(within, || {
                let made = self.copy_again(&git, &record, &kept);
                made.map_err(|code| of_time(&git, code))
            })?;
            Ignored::open(&record)
        });
        record.state = State::Stopped;
        record.kept = None;
        record.kept_head = None;
        record.writer = record
            .writer
            .begun(AgentAccess::Sandboxed, writer::boot())
            .ended(true);
        let saved = ignored.map_err(failed).and_then(|ignored| {
            Self::put(&mut held, record.clone())?;
            Ok(ignored)
        });
        held.apart(|| {
            let ignored = saved.inspect_err(|_| {
                let whole = !record.own_branch
                    || discarded_git::keep_left(&record, &copy, &self.leaving).is_ok();
                if whole {
                    let _ = self.remove_copy(&record);
                }
            })?;
            at("restored");
            self.back(&ignored, &record);
            let _ = git.output(&Verb::DropRef {
                kind: RefKind::Discarded,
                id: change_id(id),
                old: kept,
            });
            Ok(())
        })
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

    /// Commits the owner's uncommitted files on the branch the project is on, while every agent can
    /// be looked at.
    pub(super) fn owner_committed(
        &self,
        held: &mut Turn<'_>,
        root: &Path,
        message: String,
    ) -> Result<Accepted, Refusal> {
        self.settled(held, Some(root))?;
        held.apart(|| self.owner_commit(root, message))
    }

    fn owner_commit(&self, root: &Path, message: String) -> Result<Accepted, Refusal> {
        let git = self.git(root);
        git.worktrees_folder().map_err(failed)?;
        let branch = git.current_branch().map_err(failed)?;
        let head = git.id(&Verb::Head).map_err(failed)?;
        let list = List::new(root, &branch, Some(&head));
        let mut noted = Noted::new(self.layout.state_root(), list).map_err(failed)?;
        let mut owner = OwnerIndex::take(root, &mut noted).map_err(failed)?;
        let (commit, tree) =
            Self::snapshot(&git, &owner.lease(), &head, message).map_err(failed)?;
        if git.tree_of(&head).map_err(failed)? == tree {
            return Err(rejected("agents_nothing_to_commit"));
        }
        noted.list.new = Some(commit.clone());
        noted.write().map_err(failed)?;
        owner.stage().map_err(failed)?;
        at("indexed");
        if let Err(why) = advanced(&git, &noted.list, Why::CommitFirst, change_id("owner")) {
            if why == UNSETTLED {
                noted.keep = true;
                owner.leave();
            }
            return Err(failed(why));
        }
        at("moved");
        let installed = owner.install();
        noted.keep = installed == Err(UNSETTLED);
        installed.map_err(failed)?;
        Ok(Accepted { commit })
    }
}

#[cfg(test)]
#[path = "land/apart_tests.rs"]
mod apart_tests;

#[cfg(test)]
#[path = "land/deep_tests.rs"]
mod deep_tests;

#[cfg(test)]
#[path = "land/disk_tests.rs"]
mod disk_tests;

#[cfg(test)]
#[path = "land/history_tests.rs"]
mod history_tests;

#[cfg(test)]
#[path = "land/ignored_tests.rs"]
mod ignored_tests;

#[cfg(test)]
#[path = "land/in_the_way_tests.rs"]
mod in_the_way_tests;

#[cfg(test)]
#[path = "land/index_tests.rs"]
mod index_tests;

#[cfg(test)]
#[path = "land/list_tests.rs"]
mod list_tests;

#[cfg(test)]
#[path = "land/many_histories_tests.rs"]
mod many_histories_tests;

#[cfg(test)]
#[path = "land/moved_tests.rs"]
mod moved_tests;

#[cfg(test)]
#[path = "land/only_copy_tests.rs"]
mod only_copy_tests;

#[cfg(test)]
#[path = "land/putback_tests.rs"]
pub(super) mod putback_tests;

#[cfg(test)]
#[path = "land/reads_tests.rs"]
mod reads_tests;

#[cfg(all(test, target_os = "macos"))]
#[path = "land/removed_tests.rs"]
mod removed_tests;

#[cfg(test)]
#[path = "land/runs_tests.rs"]
mod runs_tests;

#[cfg(test)]
#[path = "land/settle_tests.rs"]
pub(super) mod settle_tests;

#[cfg(test)]
mod replace_tests;
#[cfg(test)]
#[path = "land/unread_tests.rs"]
mod unread_tests;

#[cfg(test)]
#[path = "land/update_tests.rs"]
mod update_tests;

#[cfg(test)]
#[path = "land/waits_tests.rs"]
mod waits_tests;

#[cfg(test)]
#[path = "land/window_tests.rs"]
mod window_tests;

#[cfg(test)]
#[path = "land/stop_tests.rs"]
mod stop_tests;

#[cfg(test)]
#[path = "land/marked_tests.rs"]
mod marked_tests;

#[cfg(test)]
#[path = "land/unborn_tests.rs"]
mod unborn_tests;
