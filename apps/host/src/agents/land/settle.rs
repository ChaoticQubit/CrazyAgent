use std::collections::BTreeSet;
use std::path::Path;

use landing::{RefKind, Verb, Why};
use sdk::Refusal;

use super::super::activity::{self, Told};
use super::super::git::{DETACHED, Git, OwnerIndex};
use super::super::records::{Record, State};
use super::super::turn::Turn;
use super::super::{AgentCaps, SEQ, failed, now_ms};
use super::list::{List, Lock, Noted, Stage};
use super::steps::at;
use super::swap::{Swap, UNWRITTEN};
use super::{change_id, in_the_way};
use in_the_way::{IN_THE_WAY, Tracked};

/// The failure of an accept, an undo, a discard or a restore whose work on files was not done in
/// its time.
pub(super) const TOOK_LONG: &str = "agents_change_took_long";

/// The code of a failure of work that has a time from the git. Inputs: the git, while that time
/// holds, and the failure. Output: [`TOOK_LONG`] once the time is over, else the failure, which
/// stays also when it says what is left of a change: [`UNSETTLED`] or [`INDEX_LEFT`].
pub(super) fn of_time(git: &Git<'_>, code: &'static str) -> &'static str {
    match git.over() && ![UNSETTLED, INDEX_LEFT].contains(&code) {
        true => TOOK_LONG,
        false => code,
    }
}

/// The refusal while an earlier change of the project is neither done nor undone.
pub(crate) const UNSETTLED: &str = "agents_landing_unsettled";

/// The failure of a change that stopped part way and could not put the project back.
const LEFT_CHANGED: &str = "agents_project_left_changed";

/// The refusal when the project's index lock is no longer the change's own, as it wrote it.
const LOCK_TAKEN: &str = "agents_index_lock_taken";

/// The failure of a change that is on its branch while the project's index is an older one.
pub(crate) const INDEX_LEFT: &str = "agents_index_left_old";

/// The failure of a change that was undone while newer files of the owner's were kept.
const SET_ASIDE: &str = "agents_files_set_aside";

/// What one move of a branch is: from which commit to which, and why.
pub(super) struct Move<'a> {
    pub(super) branch: &'a str,
    pub(super) old: &'a str,
    pub(super) new: &'a str,
    pub(super) why: Why,
}

impl List {
    /// A list of a change that names no file yet and says that the project's index is locked
    /// next. Inputs: the project's folder, the branch and the commit it is on, if any.
    pub(in super::super) fn new(root: &Path, branch: &str, old: Option<&str>) -> Self {
        let number = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            name: format!("{}-{}-{number}", now_ms(), std::process::id()),
            root: root.to_path_buf(),
            branch: branch.to_owned(),
            old: old.map(str::to_owned),
            new: None,
            back: false,
            stage: Stage::Open,
            lock: Some(Lock::Next),
            record: None,
            entries: Vec::new(),
            folders: Vec::new(),
        }
    }
}

/// Why git did not move a branch: it is no longer where the change found it, or git could not
/// write it.
fn not_moved(git: &Git<'_>, list: &List) -> &'static str {
    let branch = list.branch.clone();
    match git.id(&Verb::BranchCommit { branch }) {
        Ok(now) if list.old.as_ref() != Some(&now) => "agents_branch_moved",
        _ => "agents_branch_held",
    }
}

/// Whether a stopped change moved its branch. A branch that is where the change was to move
/// it counts only when the change had come that far, since the owner may have moved it.
fn went_through(git: &Git<'_>, list: &List) -> Result<bool, &'static str> {
    if list.stage == Stage::Back {
        return Ok(false);
    }
    let swap = Swap::open(list)?;
    if !swap.may_have_moved().map_err(|_| UNSETTLED)? {
        return Ok(false);
    }
    Ok(matches!(list.stage, Stage::Moved | Stage::Saved) || moved(git, list)?)
}

/// Whether a change's branch holds what the change set out to do. Git says nothing of a branch
/// it cannot read, so none counts only when its files are seen to be absent.
fn moved(git: &Git<'_>, list: &List) -> Result<bool, &'static str> {
    let Some(new) = &list.new else {
        return Ok(false);
    };
    let branch = list.branch.clone();
    if git
        .output(&Verb::BranchRefs {
            branch: branch.clone(),
        })?
        .is_empty()
    {
        return match Swap::open(list)?.no_branch() {
            Ok(true) => Ok(false),
            _ => Err(UNSETTLED),
        };
    }
    let now = git.id(&Verb::BranchCommit { branch })?;
    if now == *new || list.old.as_ref() == Some(&now) {
        return Ok(now == *new);
    }
    let older = if list.back {
        list.old.as_ref()
    } else {
        Some(new)
    };
    let older = older.ok_or(UNSETTLED)?.clone();
    let held = git.run(&Verb::IsAncestor { older, newer: now })?.code;
    Ok(landing::check::held(held)? != list.back)
}

/// Moves the branch of a change to its commit. Inputs: the git, the change's list, why and
/// the name its reflog line gets. Output: done, or why the branch has not moved, which is
/// `agents_landing_unsettled` when that cannot be told.
pub(super) fn advanced(
    git: &Git<'_>,
    list: &List,
    why: Why,
    id: String,
) -> Result<(), &'static str> {
    let (Some(old), Some(new)) = (&list.old, &list.new) else {
        return Err(UNSETTLED);
    };
    let ran = git.run(&Verb::MoveBranch {
        branch: list.branch.clone(),
        new: new.clone(),
        old: old.clone(),
        why,
        id,
        identity: git.owner_identity()?,
    });
    if matches!(&ran, Ok(ran) if ran.code == 0) {
        return Ok(());
    }
    match moved(git, list) {
        Ok(true) => Ok(()),
        Ok(false) => Err(ran.map_or_else(|why| why, |_| not_moved(git, list))),
        Err(_) => Err(UNSETTLED),
    }
}

impl AgentCaps {
    /// Moves a branch, and the project's files and index with it when the project has it
    /// checked out, then saves the agent's record. A branch another working copy has checked
    /// out is not moved. What is to be done is on the disk before the first step, so a stop
    /// at any moment is finished or undone by [`Self::settled`], and so is one that takes longer
    /// than `change_within` before its branch moves. Every agent can be looked at meanwhile.
    /// Inputs: the turn, the git, the move and the record once it is done. Output: whether the
    /// project's index is up to date, or the refusal with the project as it was.
    pub(super) fn landed(
        &self,
        held: &mut Turn<'_>,
        git: &Git<'_>,
        to: &Move<'_>,
        record: Record,
    ) -> Result<bool, Refusal> {
        let noted = held.apart(|| self.moved_on(git, to, record))?;
        self.finished_change(held, git, noted).map_err(failed)
    }

    /// Does a move up to the moment its branch has moved. Output: its list, or the refusal with
    /// the project as it was.
    fn moved_on(&self, git: &Git<'_>, to: &Move<'_>, record: Record) -> Result<Noted, Refusal> {
        let id = change_id(&record.id);
        let mut list = List::new(git.root, to.branch, Some(to.old));
        list.new = Some(to.new.to_owned());
        list.back = to.why == Why::Undo;
        list.record = Some(record);
        let mut noted = Noted::new(self.layout.state_root(), list).map_err(failed)?;
        let ready = match git.current_branch() {
            Ok(on) if on == to.branch => git.within(git.limits.change_within, || {
                Self::switched(git, &mut noted, to).map_err(|code| of_time(git, code))
            }),
            Ok(_) | Err(DETACHED) => {
                noted.list.lock = None;
                Self::free(git, to.branch)
            }
            Err(why) => Err(why),
        };
        let ran = ready.and_then(|()| {
            if noted.list.lock.is_some() {
                let whole = Swap::open(&noted.list)?.lock_whole();
                if !whole.map_err(|_| UNSETTLED)? {
                    return Err(LOCK_TAKEN);
                }
            }
            noted.list.stage = Stage::Ready;
            if let Err(why) = noted.write() {
                noted.list.stage = Stage::Open;
                return Err(why);
            }
            at("ready");
            advanced(git, &noted.list, to.why, id)
        });
        match ran {
            Ok(()) => {
                at("moved");
                Ok(noted)
            }
            Err(UNSETTLED) => {
                noted.keep = true;
                Err(failed(UNSETTLED))
            }
            Err(why) => Err(failed(self.undone_change(noted, why))),
        }
    }

    /// Refuses a branch another working copy has checked out.
    fn free(git: &Git<'_>, branch: &str) -> Result<(), &'static str> {
        let copies = landing::listing(&git.output(&Verb::List)?)?;
        if copies
            .iter()
            .any(|copy| copy.branch.as_deref() == Some(branch))
        {
            return Err("agents_target_checked_out_elsewhere");
        }
        Ok(())
    }

    /// Switches the project's files and makes its next index, keeping the owner's
    /// uncommitted files. It refuses before any file is moved when the change would write
    /// over one, ignored files included. What stands at each path is read before git and the
    /// host look for such files, so a file that comes later is not the one the list names. Git only looks at the project: it writes the new
    /// files into a folder of the change's own, and the host moves them.
    fn switched(git: &Git<'_>, noted: &mut Noted, to: &Move<'_>) -> Result<(), &'static str> {
        let mut owner = OwnerIndex::take(git.root, noted)?;
        let done = (|| {
            let lease = owner.lease();
            git.no_programs(&lease)?;
            git.run(&Verb::Refresh {
                lease: lease.clone(),
            })?;
            let listed = git.changed(to.old, to.new, false)?;
            let changes = landing::diff::raw(&listed)?;
            let swap = Swap::open(&noted.list)?;
            let seen = swap.seen(&changes)?;
            at("seen");
            in_the_way::clear_of(git, git.root, &changes, Tracked::OwnersIndex(to.old))?;
            at("cleared");
            let may = git.run(&Verb::MaySwitch {
                lease: lease.clone(),
                from: to.old.to_owned(),
                to: to.new.to_owned(),
            })?;
            if may.code != 0 {
                return Err(IN_THE_WAY);
            }
            let staging = swap.staging()?;
            at("staging");
            let written = git.output(&Verb::SwitchFiles {
                lease: Some(owner.lease_in(staging)),
                from: to.old.to_owned(),
                to: to.new.to_owned(),
            });
            written.map_err(|_| UNWRITTEN)?;
            let (entries, folders) = swap.entries(git, to.old, &changes, seen)?;
            noted.list.entries = entries;
            noted.list.folders = folders;
            noted.write()?;
            at("listed");
            Swap::open(&noted.list)?.switch(|| git.over())?;
            at("switched");
            git.run(&Verb::Refresh { lease })?;
            owner.stage()?;
            at("indexed");
            Ok(())
        })();
        owner.leave();
        done
    }

    /// Does what is left of a change whose branch has moved: the index, the agent's refs and
    /// record, and the older files, of which one written to meanwhile is kept. From its first
    /// step the list says that the branch has moved, so nothing is taken back any more. A
    /// record that cannot be written now is held in memory and its list stays for the next
    /// time, as it does when a lock cannot be looked at. What can write the agent's copy stays
    /// as last noted, since a list can be older. Output: whether the project's index is up to
    /// date, or the refusal while that cannot be told.
    fn finished_change(
        &self,
        held: &mut Turn<'_>,
        git: &Git<'_>,
        mut noted: Noted,
    ) -> Result<bool, &'static str> {
        let (indexed, unlocked) = held.apart(|| self.installed(git, &mut noted))?;
        let saved = Self::saved(held, git, &noted.list);
        at("saved");
        held.apart(|| self.swept(noted, saved, unlocked));
        Ok(indexed)
    }

    /// Puts the index of a change whose branch has moved in its place. Output: whether the
    /// project's index is up to date and whether its lock is gone, or the refusal while that
    /// cannot be told.
    fn installed(&self, git: &Git<'_>, noted: &mut Noted) -> Result<(bool, bool), &'static str> {
        noted.keep = true;
        if !matches!(noted.list.stage, Stage::Moved | Stage::Saved) {
            Self::whole_or_none(&noted.list).map_err(|_| UNSETTLED)?;
            noted.list.stage = Stage::Moved;
            let _ = noted.write();
            at("told");
        }
        let list = &noted.list;
        let swap = Swap::open(list).map_err(|_| UNSETTLED)?;
        let installed = swap.install().map_err(|_| UNSETTLED)?;
        let indexed = installed || !swap.index_differs(git);
        if !indexed {
            self.told(list, Told::OldIndex);
        }
        let unlocked = swap.unlock().is_ok();
        at("installed");
        Ok((indexed, unlocked))
    }

    /// Saves the record of a change whose branch has moved. Output: whether the disk has it, yes
    /// for a change that has none or whose agent is no longer known.
    fn saved(held: &mut Turn<'_>, git: &Git<'_>, list: &List) -> bool {
        let Some(mut record) = list.record.clone().filter(|_| list.stage != Stage::Saved) else {
            return true;
        };
        if held.records.get(&record.id).is_none() {
            return held.records.is_absent(&record.id);
        }
        let mut saved = true;
        if let (State::Discarded, Some(kept)) = (record.state, &record.kept) {
            saved = held.apart(|| Self::kept_again(git, &record.id, kept));
        }
        if let Some(stored) = held.records.get(&record.id) {
            record.writer = stored.writer.clone();
        }
        if Self::put(held, record.clone()).is_err() {
            held.records.hold(record);
            saved = false;
        }
        saved
    }

    /// Removes what a change whose branch has moved left of its own, its list too once nothing is
    /// left to do. Inputs: its list, whether its record is saved and whether its lock is gone.
    fn swept(&self, mut noted: Noted, saved: bool, unlocked: bool) {
        let list = &noted.list;
        let Ok(swap) = Swap::open(list) else {
            return;
        };
        let left = swap.sweep(BTreeSet::new(), true);
        let places: Vec<_> = left.waiting.iter().chain(&left.kept).cloned().collect();
        if !places.is_empty() {
            self.told(list, Told::Kept(&places));
        }
        noted.keep = false;
        if !saved || !left.whole() || !unlocked {
            if saved {
                noted.list.stage = Stage::Saved;
            }
            noted.keep_only(&left.unsettled);
        }
        at("swept");
    }

    /// Removes a change's own lock that cannot take the place of the index any more, so that a
    /// list that says its branch has moved never stands beside one that is not whole, which
    /// says that it has not. Input: the list. Output: the error of a lock that cannot be looked
    /// at or removed.
    fn whole_or_none(list: &List) -> std::io::Result<()> {
        let swap = Swap::open(list).map_err(|_| std::io::ErrorKind::NotFound)?;
        if swap.lock_ours()? && !swap.lock_whole()? {
            swap.unlock()?;
        }
        Ok(())
    }

    /// Adds a row on a change to its project's activity, none for the owner's own commit.
    fn told(&self, list: &List, told: Told<'_>) {
        if let Some(record) = &list.record {
            activity::tell(self.layout.state_root(), record, told, now_ms());
        }
    }

    /// Has the discarded ref of an agent hold a commit, whatever held it before.
    fn kept_again(git: &Git<'_>, id: &str, commit: &str) -> bool {
        git.output(&Verb::KeepRef {
            kind: RefKind::Discarded,
            id: change_id(id),
            new: commit.to_owned(),
        })
        .is_ok()
    }

    /// Takes a change back that has not moved its branch. The list says so before the first
    /// file is put back; one that said the change was ready and cannot be written leaves
    /// everything for the next time, and so does a lock that cannot be looked at. Inputs: its
    /// list and why it stopped. Output: that reason, or the failure that says where files of
    /// the owner's are now.
    fn undone_change(&self, mut noted: Noted, why: &'static str) -> &'static str {
        noted.keep = true;
        let said = std::mem::replace(&mut noted.list.stage, Stage::Back);
        if said != Stage::Back && noted.write().is_err() && said == Stage::Ready {
            return UNSETTLED;
        }
        let list = &noted.list;
        let Ok(swap) = Swap::open(list) else {
            return UNSETTLED;
        };
        let Ok(unsettled) = swap.undo() else {
            return UNSETTLED;
        };
        let unlocked = swap.unlock().is_ok();
        at("unlocked");
        let left = swap.sweep(unsettled, false);
        if let Some(kept) = &left.kept {
            self.told(list, Told::Kept(std::slice::from_ref(kept)));
        }
        let stay = !left.unsettled.is_empty() || !left.waiting.is_empty();
        if stay {
            self.told(list, Told::Left(&left.waiting));
        }
        let why = match &left.kept {
            _ if stay => LEFT_CHANGED,
            _ if left.unread || !unlocked => UNSETTLED,
            Some(_) => SET_ASIDE,
            None => why,
        };
        noted.keep = false;
        if !left.whole() || !unlocked {
            noted.keep_only(&left.unsettled);
        }
        why
    }

    /// Finishes or undoes every change a stopped host left, or one that could not be settled
    /// when it was made: done once its branch has moved, undone when it has not. One that
    /// cannot be settled now stays for the next time. Every agent can be looked at meanwhile.
    /// Inputs: the turn, and the project folder, none for every project at a start. Output: the
    /// refusal when one stays or the disk does not give every list.
    pub(in super::super) fn settled(
        &self,
        held: &mut Turn<'_>,
        root: Option<&Path>,
    ) -> Result<(), Refusal> {
        let mut all = Ok(());
        if root.is_none() {
            self.ignored_back(held);
            Self::sweep_open_projects(held);
        }
        let (lists, whole) = held.apart(|| Noted::all(self.layout.state_root()));
        if !whole {
            all = Err(failed(UNSETTLED));
        }
        for noted in lists {
            if root.is_some_and(|root| root != noted.list.root) {
                continue;
            }
            let name = noted.list.name.clone();
            if held.heads.remove(&name) || root.is_none() {
                let looked = Swap::open(&noted.list).map(|swap| swap.unlock_head());
                if !matches!(looked, Ok(Ok(()))) {
                    eprintln!("{UNSETTLED} HEAD.lock");
                    held.heads.insert(name);
                    all = Err(failed(UNSETTLED));
                    continue;
                }
            }
            if let Err(why) = self.settled_one(held, noted) {
                eprintln!("{UNSETTLED} {why}");
                all = Err(failed(UNSETTLED));
            }
        }
        all
    }

    fn settled_one(&self, held: &mut Turn<'_>, noted: Noted) -> Result<(), &'static str> {
        let root = noted.list.root.clone();
        let git = self.git(&root);
        let record = noted.list.record.clone();
        let branch = noted.list.branch.clone();
        let (done, on) = held.apart(|| {
            let done = went_through(&git, &noted.list);
            (done, git.id(&Verb::BranchCommit { branch }).ok())
        });
        let done = done?;
        let stays = !done && on.is_some() && on != noted.list.old;
        let why = if done {
            self.finished_change(held, &git, noted)?;
            None
        } else {
            let why = held.apart(|| self.undone_change(noted, ""));
            Some(why).filter(|why| matches!(*why, LEFT_CHANGED | UNSETTLED))
        };
        if let Some(record) = record
            && why.is_none()
        {
            let told = Told::Settled { done, stays };
            activity::tell(self.layout.state_root(), &record, told, now_ms());
        }
        why.map_or(Ok(()), Err)
    }

    /// Whether a change of any project is neither done nor undone, yes when that cannot be told.
    pub(super) fn unsettled(&self) -> bool {
        let (lists, whole) = Noted::all(self.layout.state_root());
        !whole || !lists.is_empty()
    }
}
