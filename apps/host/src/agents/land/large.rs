use std::collections::{BTreeSet, VecDeque};
use std::time::Duration;

use landing::Verb;
use landing::diff::{self, RawChange};
use sdk::Refusal;

use super::super::aside::late::Since;
use super::super::git::{FAILED, Git};
use super::super::reads::READING;
use super::super::records::Record;
use super::super::{AgentCaps, Held, failed, now_ms};
use super::ignored::{Ignored, Moves, noted};
use super::left_lock::LOCKED;
use super::lost::{Loss, Lost};
use super::settle::of_time;
use super::steps::{at, checking, stopped};
use super::{links, subject};
use kernel_storage::folder::{Below, Stood};

/// The refusal of a copy git did not read whole.
pub(in super::super) const UNREAD: &str = "agents_copy_unread";

/// The size from which git holds a file whole no longer, and from which one is named as what
/// may keep git from reading a copy.
const LARGE: u64 = 512 << 20;

/// The most entries of a copy that are looked at for large files.
const LOOKED_AT_MAX: usize = 200_000;

/// The most large files that are moved out of a copy to read it without them.
const MOVED_MAX: usize = 10_000;

/// The large files of a copy, sorted, those nearest its top looked for first, until the time for
/// it is over. The copy's own `.git` is not looked into, since git reads the copy without it.
/// Inputs: the copy and whether the time is over, asked for each entry.
pub(super) fn large(copy: &Below, over: impl Fn() -> bool) -> Vec<Vec<u8>> {
    let mut folders = VecDeque::from([Vec::new()]);
    let mut found = Vec::new();
    let mut looked_at = 0;
    'all: while let Some(folder) = folders.pop_front() {
        let Ok(Some(below)) = copy.below(&folder) else {
            continue;
        };
        for (name, _) in below.names(b"").unwrap_or_default() {
            if looked_at == LOOKED_AT_MAX || over() {
                break 'all;
            }
            looked_at += 1;
            if folder.is_empty() && name == b".git" {
                continue;
            }
            let stood = below.stood(&name);
            let path = match folder.is_empty() {
                true => name,
                false => [&folder[..], b"/", &name].concat(),
            };
            match stood {
                Ok(Stood::Folder(_)) => folders.push_back(path),
                Ok(Stood::Thing(mark)) if mark.size() >= LARGE => found.push(path),
                _ => {}
            }
        }
    }
    found.sort();
    found
}

/// The loss of a large file.
fn loss(path: &[u8]) -> Loss {
    Loss::file(path, "larger than 512 MB")
}

/// What a discard keeps of a copy, whose large files may be out of it.
pub(super) struct Rest {
    /// The commit that keeps the changes.
    pub(super) snapshot: String,
    /// The agent's last commit, none for a copy with a git folder of its own or without a branch.
    pub(super) head: Option<String>,
    /// What it does not keep. Nothing when git read the copy whole.
    pub(super) lost: Lost,
    /// The part the large files are in.
    pub(super) part: Option<u32>,
    /// What was read of the copy, none when nothing was.
    seen: Option<Seen>,
}

impl Rest {
    /// A copy that was read whole. Inputs: the commit that keeps its changes with its tree, and the
    /// agent's last commit.
    fn whole((snapshot, tree): (String, String), head: Option<String>) -> Self {
        let last_read = BTreeSet::new();
        Self {
            snapshot,
            head,
            lost: Lost::new(),
            part: None,
            seen: Some(Seen { tree, last_read }),
        }
    }
}

/// A copy as git read it, whole or without its large files.
struct Seen {
    tree: String,
    /// The index entries of the large files git tracks, as they were last read.
    last_read: BTreeSet<Vec<u8>>,
}

/// The entry of a file as the index takes it. Inputs: its mode, its object and its path.
fn entry(mode: u32, object: &str, path: &[u8]) -> Vec<u8> {
    let entry = format!("{mode:06o} {object} 0\t");
    [entry.as_bytes(), path, b"\0"].concat()
}

/// The entry of a file that is missing.
fn entry_of(gone: &RawChange<'_>) -> Vec<u8> {
    entry(gone.old_mode, gone.old_oid, gone.path)
}

/// The entries of the index of a copy whose files are missing, each as the index takes it again.
fn missing(git: &Git<'_>, record: &Record) -> Result<BTreeSet<Vec<u8>>, &'static str> {
    let lease = AgentCaps::lease(record);
    let out = git.output(&Verb::Gone { lease })?;
    let gone = diff::raw(&out).map_err(|_| UNREAD)?;
    Ok(gone.iter().map(entry_of).collect())
}

/// Entries as the index takes them.
fn together(entries: &BTreeSet<Vec<u8>>) -> Vec<u8> {
    entries.iter().flatten().copied().collect()
}

/// Puts entries into the index of an agent's copy.
fn indexed(git: &Git<'_>, record: &Record, entries: &[u8]) -> Result<(), &'static str> {
    if entries.is_empty() {
        return Ok(());
    }
    let lease = AgentCaps::lease(record);
    let put = git.told(&Verb::IndexInfo { lease }, entries);
    put.map(drop).map_err(|_| FAILED)
}

/// Stages everything in an agent's copy with a fixed number of git runs and puts entries into its
/// index. It goes on from the last look at the copy ([`Git::look_again`]), and from the copy's own
/// index where git cannot, and is kept for the next one unless entries were put in. A folder git holds
/// a link in place of stays a link unless the copy was looked through since ([`staged_with`]).
/// Output: the tree, or the failure as [`AgentCaps::staged`] gives it.
pub(super) fn staged_again(
    git: &Git<'_>,
    record: &Record,
    entries: &[u8],
) -> Result<String, &'static str> {
    let lease = AgentCaps::lease(record);
    let staged = || {
        git.no_programs(&lease)?;
        git.look_again(&lease, || {
            git.stage_all(&lease)?;
            indexed(git, record, entries)?;
            let lease = lease.clone();
            git.id(&Verb::WriteTree { lease })
        })
    };
    let tree = staged()
        .or_else(|code| match git.look_forgotten() {
            true => staged(),
            false => Err(code),
        })
        .map_err(|code| of_index(git, code))?;
    if entries.is_empty() {
        git.look_ended(&tree);
    }
    Ok(tree)
}

/// Stages everything in an agent's copy, the files of what is a repository no more too, and puts
/// entries into its index. What it looks through is as long as the copy makes it, so no other agent
/// may wait for it. Output: as [`staged_again`].
pub(super) fn staged_with(
    git: &Git<'_>,
    record: &Record,
    entries: &[u8],
) -> Result<String, &'static str> {
    let first = staged_again(git, record, entries)?;
    let outgrown = links::outgrown(git, record, &first).map_err(|code| of_index(git, code))?;
    if outgrown.is_empty() {
        return Ok(first);
    }
    indexed(git, record, &outgrown).map_err(|code| of_index(git, code))?;
    staged_again(git, record, entries)
}

/// The index entries of large files as they were last read: as the last tree the owner was shown has
/// them, else as the agent's own index does. Inputs: the git, the record, the files, sorted, their
/// entries in that index and the tree, none when nothing was shown since the agent staged something.
fn last_read(
    git: &Git<'_>,
    record: &Record,
    files: &[Vec<u8>],
    own: BTreeSet<Vec<u8>>,
    shown: Option<String>,
) -> BTreeSet<Vec<u8>> {
    let from = record.base.clone();
    let changed = shown.and_then(|to| git.output(&Verb::ChangedTree { from, to }).ok());
    let changed = changed.as_deref().and_then(|out| diff::raw(out).ok());
    let mut entries = own;
    for change in changed.unwrap_or_default() {
        let path = |file: &Vec<u8>| (**file).cmp(change.path);
        if files.binary_search_by(path).is_err() {
            continue;
        }
        let named = [b"\t", change.path, b"\0"].concat();
        entries.retain(|entry| !entry.ends_with(&named));
        entries.insert(entry(change.new_mode, change.new_oid, change.path));
    }
    entries
}

/// Moves the large files out of a copy and reads it without them. Inputs: the git, the record,
/// its files outside the copy, the large files and the last tree the owner was shown. Output: the
/// part they are in, and what was read or why nothing was.
fn beside(
    git: &Git<'_>,
    record: &Record,
    ignored: &Ignored,
    files: &[Vec<u8>],
    shown: Option<String>,
) -> (Option<u32>, Result<Seen, &'static str>) {
    if files.is_empty() || files.len() > MOVED_MAX {
        return (None, Err(UNREAD));
    }
    let before = match missing(git, record) {
        Ok(before) => before,
        Err(code) => return (None, Err(code)),
    };
    let (part, all) = ignored.moved_out(files, || git.over());
    if !all {
        return (part, Err(UNREAD));
    }
    let seen = missing(git, record).and_then(|after| {
        let own = after.difference(&before).cloned().collect();
        let last_read = last_read(git, record, files, own, shown);
        let tree = staged_with(git, record, &together(&last_read))?;
        Ok(Seen { tree, last_read })
    });
    (part, seen)
}

/// Moves an agent's files into its copy again, or has Activity name their folder, when a discard ends
/// in a panic after it moved them out. Holds nothing once the discard is on record.
struct Unwound<'a>(Option<(&'a AgentCaps, &'a Ignored, &'a Record)>);

impl Drop for Unwound<'_> {
    fn drop(&mut self) {
        if let Some((caps, ignored, record)) = self.0
            && std::thread::panicking()
            && !stopped()
        {
            caps.back(ignored, record);
        }
    }
}

/// A moment, in milliseconds since the epoch, that no file written from now on has as its time: the
/// disk's clock goes on in steps and may be one behind.
fn a_moment() -> u64 {
    const STEP_MAX: Duration = Duration::from_millis(11);
    let moment = now_ms();
    std::thread::sleep(STEP_MAX);
    moment
}

impl AgentCaps {
    /// Stops an agent, keeps its changes under a ref of its own, sets the files git ignores aside
    /// and deletes its copy, refused unless its changes are the tree `shown`, the one the caller's
    /// diff was read at, empty for changes the owner could not be shown, of which what git cannot
    /// read is lost. The copy is read, looked through and deleted while every other agent goes on,
    /// and it is staged once more before anything is taken out of it. While something is lost it is
    /// refused with everything back in the copy, and what is lost is held. What is written into the copy
    /// from the look on keeps it, beside the others and told of. With `without`, the lines
    /// the owner read of what is held, it goes on, and is refused when they are others now.
    pub(in super::super) fn discard_of(
        &self,
        id: &str,
        shown: &str,
        without: Option<&[String]>,
    ) -> Result<(), Refusal> {
        let (mut held, still) = self.decision_on(id, shown)?;
        held.decides_on(id);
        drop(still);
        let moved = self.may_discard(&mut held, id, shown)?;
        let record = Self::record(&held, id)?;
        let ignored = Ignored::open(&record).map_err(failed)?;
        let mut unwound = Unwound(Some((self, &ignored, &record)));
        let looked = now_ms();
        let git = self.git(&record.root);
        let rest = held.apart(|| {
            at("copy apart");
            if !shown.is_empty() {
                return self.shown_rest(&git, &record, shown, moved).map(Ok);
            }
            let _turn = self.reads.turn();
            Ok(self.rest(&git, &record, &ignored).map_err(failed))
        })?;
        let done = rest.and_then(|rest| {
            let (lost, moves) = held.apart(|| {
                at("copy read");
                if shown.is_empty() && rest.lost.is_empty() {
                    return Err(failed(READING));
                }
                self.taken_out(&git, &record, &ignored, &rest, moved)
            })?;
            Self::may_lose(&mut held, id, &lost, without)?;
            let as_read = held.apart(|| {
                git.within(git.limits.copy_within, || {
                    checking();
                    let asked = Self::untouched(&git, &record, &rest, &moves, &lost);
                    asked
                        .map_err(|code| of_time(&git, code))?
                        .ok_or_else(|| of_time(&git, moved))
                })
            });
            let asked = as_read.map_err(failed)?;
            at("copy unchanged");
            let read = Since {
                files: looked,
                folders: asked,
            };
            let record = self.discard_rest(&mut held, id, &rest, read)?;
            Ok((rest.part, record))
        });
        match done {
            Ok((part, record)) => {
                unwound.0 = None;
                held.apart(|| ignored.dropped(part));
                let removed = self.deleted(&mut held, &record, Some(record.since()));
                self.disk_told(&record, removed).map_err(failed)
            }
            Err(refused) => {
                held.apart(|| self.back(&ignored, &record));
                Err(refused)
            }
        }
    }

    /// Looks through a copy that was read for a discard, then moves the files git ignores out of it
    /// once no read looks at it and it is still as it was read. No other agent waits for any of it, since none can read this copy until the
    /// decision is over. Inputs: the git, the record, its files outside the copy, what was read and what
    /// another tree is refused with. Output: what a discard would lose, with what tells whether the copy
    /// changed since, or the refusal.
    fn taken_out(
        &self,
        git: &Git<'_>,
        record: &Record,
        ignored: &Ignored,
        rest: &Rest,
        moved: &'static str,
    ) -> Result<(Lost, Moves), Refusal> {
        let within = git.limits.copy_within;
        let mut lost = git.within(within, || {
            let mut lost = links::unlooked(git, record, &rest.snapshot);
            lost.extend(ignored.repositories(git, record));
            lost.extend(rest.lost.iter().cloned());
            lost
        });
        at("copy looked through");
        drop(self.reads.changing(Some(&record.id))?);
        let left_out = git.within(within, || {
            checking();
            let note = noted(git, record, &ignored.copy, &lost);
            at("copy noted");
            Self::unmoved(git, record, rest, moved).map_err(|code| of_time(git, code))?;
            at("copy checked");
            Ok(ignored.set_aside(git, record, note))
        });
        at("ignored files out");
        let (left_out, moves) = left_out.map_err(failed)?;
        lost.extend(left_out);
        Ok((lost, moves))
    }

    /// Whether a copy whose ignored files are out of it is as it was noted before it was staged for
    /// the last time. Inputs: the git, the record, what was read, the moves and what a discard loses.
    /// Output: when that was asked, in milliseconds since the epoch, none for a copy that changed, or
    /// the failure.
    fn untouched(
        git: &Git<'_>,
        record: &Record,
        rest: &Rest,
        moves: &Moves,
        lost: &Lost,
    ) -> Result<Option<u64>, &'static str> {
        let asked = a_moment();
        let same = !moves.changed_since(git, record, lost);
        Ok((same && Self::shared_head(git, record)? == rest.head).then_some(asked))
    }

    /// Commits the changes of a copy that must be the tree `shown`. Inputs: the git, the record, that
    /// tree and what another one is refused with. Output: what is kept, or the refusal.
    fn shown_rest(
        &self,
        git: &Git<'_>,
        record: &Record,
        shown: &str,
        moved: &'static str,
    ) -> Result<Rest, Refusal> {
        let head = Self::shared_head(git, record).map_err(failed)?;
        let made = Self::snapshot_over(git, record, head.as_deref());
        let made = made.map_err(|code| self.unread_by_read(record, code))?;
        if made.1 != shown {
            return Err(failed(moved));
        }
        Ok(Rest::whole(made, head))
    }

    /// Commits what git can read of a copy whose changes could not be shown: all of it, else
    /// everything beside the large files, which are moved out of the copy while those git tracks
    /// count as they were last read, else nothing after the agent's last commit. All of it takes
    /// at most twice as long as one read of a copy may. Inputs: the git, the record and its files
    /// outside the copy. Output: what is kept, or the failure. The caller puts the files back.
    fn rest(
        &self,
        git: &Git<'_>,
        record: &Record,
        ignored: &Ignored,
    ) -> Result<Rest, &'static str> {
        let head = Self::shared_head(git, record)?;
        git.within(git.limits.copy_within * 2, || {
            match Self::snapshot_over(git, record, head.as_deref()) {
                Ok(made) => return Ok(Rest::whole(made, head)),
                Err(UNREAD) => {}
                Err(code) => return Err(code),
            }
            let files = large(&ignored.copy, || git.over());
            let mut lost: Lost = files.iter().map(|path| loss(path)).collect();
            let shown = git.index_stamp();
            let shown = shown.and_then(|stamp| self.reads.last_shown(&record.id, stamp));
            let (part, seen) = beside(git, record, ignored, &files, shown);
            let over = head.clone().unwrap_or_else(|| record.base.clone());
            let kept = seen.and_then(|seen| {
                let snapshot =
                    Self::committed(git, seen.tree.clone(), &over, subject(&record.task))?;
                Ok((snapshot, seen))
            });
            let (snapshot, seen) = match kept {
                Ok((snapshot, seen)) => (snapshot, Some(seen)),
                Err(code) if of_copy(code) == UNREAD => {
                    lost.insert(everything(record, head.is_some()));
                    (over, None)
                }
                Err(code) => return Err(code),
            };
            Ok(Rest {
                snapshot,
                head,
                lost,
                part,
                seen,
            })
        })
    }

    /// Refuses a copy that is not as it was read, or that git cannot read again. Inputs: the git, the
    /// record, what was read and the refusal of another tree or last commit.
    fn unmoved(
        git: &Git<'_>,
        record: &Record,
        rest: &Rest,
        moved: &'static str,
    ) -> Result<(), &'static str> {
        let Some(seen) = &rest.seen else {
            return Ok(());
        };
        match staged_again(git, record, &together(&seen.last_read)) {
            Ok(tree) if tree == seen.tree && Self::shared_head(git, record)? == rest.head => Ok(()),
            Err(code) if of_copy(code) != UNREAD || rest.lost.is_empty() => Err(of_copy(code)),
            _ => Err(moved),
        }
    }

    /// The refusal of a read, which for a copy git did not read whole has the large files in it held
    /// as what a discard cannot keep. They are looked for within `copy_within` before anything is
    /// held, and the caller holds nothing. Inputs: the record and the code.
    pub(in super::super) fn unread_by_read(&self, record: &Record, code: &'static str) -> Refusal {
        if code == UNREAD {
            let git = self.git(&record.root);
            let losses = git.within(git.limits.copy_within, || losses(&git, record));
            named(&mut self.held.look(), record, losses);
        }
        failed(code)
    }
}

/// The loss of a whole copy down to the commit that is kept. Inputs: the record and whether that
/// is the agent's last one.
fn everything(record: &Record, committed: bool) -> Loss {
    let what = match (record.own_branch, committed) {
        (true, _) => "Every change the agent made to files",
        (false, true) => "Every change since the last commit on the agent's branch",
        (false, false) => "Every change the agent made, its commits too",
    };
    Loss::everything(what, "Git could not read the copy")
}

/// The large files in an agent's copy, as far as the time of the git lets it be looked through.
fn losses(git: &Git<'_>, record: &Record) -> Lost {
    let copy = Below::open(&AgentCaps::worktree(record));
    let found = copy.map(|copy| large(&copy, || git.over()));
    let found = found.unwrap_or_default();
    found.iter().map(|path| loss(path)).collect()
}

/// Holds an agent's large files, unless what is held has them all and more.
fn named(held: &mut Held, record: &Record, losses: Lost) {
    let known = held.unkept.entry(record.id.clone()).or_default();
    if !losses.is_subset(known) {
        *known = losses;
    }
}

/// The code of a failure to read a copy: [`UNREAD`] for a git that failed or was stopped.
pub(super) fn of_copy(code: &'static str) -> &'static str {
    if code == FAILED { UNREAD } else { code }
}

/// The code of a failure to stage a copy: [`LOCKED`] when another git held its index, else as
/// [`of_copy`] says.
pub(super) fn of_index(git: &Git<'_>, code: &'static str) -> &'static str {
    match git.locked() {
        true => LOCKED,
        false => of_copy(code),
    }
}

#[cfg(test)]
#[path = "large_tests.rs"]
pub(super) mod tests;

#[cfg(test)]
#[path = "press_tests.rs"]
mod press_tests;

#[cfg(test)]
#[path = "lost_tests.rs"]
mod lost_tests;

#[cfg(test)]
#[path = "first_press_tests.rs"]
mod first_press_tests;

#[cfg(test)]
#[path = "noted_tests.rs"]
mod noted_tests;
