use std::collections::{BTreeSet, VecDeque};

use landing::Verb;
use landing::diff::{self, RawChange};
use sdk::Refusal;

use super::super::git::{FAILED, Git};
use super::super::reads::READING;
use super::super::records::Record;
use super::super::{AgentCaps, Held, failed};
use super::below::{Below, Stood};
use super::ignored::Ignored;
use super::left_lock::LOCKED;
use super::lost::{Loss, Lost};
use super::steps::at;
use super::{MOVED, links, subject};

/// The refusal of a copy git did not read whole.
pub(in super::super) const UNREAD: &str = "agents_copy_unread";

/// The size from which git holds a file whole no longer, and from which one is named as what
/// may keep git from reading a copy.
const LARGE: u64 = 512 << 20;

/// The most entries of a copy that are looked at for large files.
const LOOKED_AT_MAX: usize = 200_000;

/// The most large files that are moved out of a copy to read it without them.
const MOVED_MAX: usize = 10_000;

/// The large files of a copy, sorted, those nearest its top looked for first. The copy's own
/// `.git` is not looked into, since git reads the copy without it.
pub(super) fn large(copy: &Below) -> Vec<Vec<u8>> {
    let mut folders = VecDeque::from([Vec::new()]);
    let mut found = Vec::new();
    let mut looked_at = 0;
    while let Some(folder) = folders.pop_front() {
        for (name, _) in copy.names(&folder).unwrap_or_default() {
            if looked_at == LOOKED_AT_MAX {
                break;
            }
            looked_at += 1;
            let path = match folder.is_empty() {
                true if name == b".git" => continue,
                true => name,
                false => [&folder[..], b"/", &name].concat(),
            };
            match copy.stood(&path) {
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
    /// What was read of a copy without its large files, none when nothing was.
    seen: Option<Seen>,
}

impl Rest {
    /// A copy that was read whole. Inputs: the commit that keeps its changes and the agent's last
    /// commit.
    pub(super) fn whole(snapshot: String, head: Option<String>) -> Self {
        Self {
            snapshot,
            head,
            lost: Lost::new(),
            part: None,
            seen: None,
        }
    }
}

/// A copy as git read it without its large files.
struct Seen {
    tree: String,
    /// The index entries of the large files git tracks, as they were last read.
    last_read: Vec<u8>,
}

/// The entries of the index of a copy whose files are missing, each as the index takes it again.
fn missing(git: &Git<'_>, record: &Record) -> Result<BTreeSet<Vec<u8>>, &'static str> {
    let lease = AgentCaps::lease(record);
    let out = git.output(&Verb::Gone { lease })?;
    let entry = |change: &RawChange<'_>| {
        let entry = format!("{:06o} {} 0\t", change.old_mode, change.old_oid);
        [entry.as_bytes(), change.path, b"\0"].concat()
    };
    let gone = diff::raw(&out).map_err(|_| UNREAD)?;
    Ok(gone.iter().map(entry).collect())
}

/// Stages everything in an agent's copy, the files of what is a repository no more too, and puts
/// entries into its index. Output: the tree, or the failure as [`AgentCaps::staged`] gives it.
pub(super) fn staged_with(
    git: &Git<'_>,
    record: &Record,
    entries: &[u8],
) -> Result<String, &'static str> {
    let lease = AgentCaps::lease(record);
    let put = |entries: &[u8]| {
        if entries.is_empty() {
            return Ok(());
        }
        let lease = lease.clone();
        let put = git.told(&Verb::IndexInfo { lease }, entries);
        put.map(drop).map_err(|_| FAILED)
    };
    let tree = || {
        git.stage_all(&lease)?;
        put(entries)?;
        let lease = lease.clone();
        git.id(&Verb::WriteTree { lease })
    };
    let staged = || {
        git.no_programs(&lease)?;
        let first = tree()?;
        let outgrown = links::outgrown(git, record, &first)?;
        if outgrown.is_empty() {
            return Ok(first);
        }
        put(&outgrown)?;
        tree()
    };
    staged().map_err(|code| of_index(git, code))
}

/// Moves the large files out of a copy and reads it without them. Inputs: the git, the record,
/// its files outside the copy and the large files. Output: the part they are in, and what was
/// read or why nothing was.
fn beside(
    git: &Git<'_>,
    record: &Record,
    ignored: &Ignored,
    files: &[Vec<u8>],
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
        let last_read: Vec<u8> = after.difference(&before).flatten().copied().collect();
        let tree = staged_with(git, record, &last_read)?;
        Ok(Seen { tree, last_read })
    });
    (part, seen)
}

/// Keeps an agent apart while its copy is read outside the hold on all agents: until this is
/// dropped nothing starts in the copy, reads it or decides on it.
struct Apart<'a> {
    caps: &'a AgentCaps,
    id: &'a str,
}

impl Drop for Apart<'_> {
    fn drop(&mut self) {
        self.caps.held().apart.remove(self.id);
    }
}

impl AgentCaps {
    /// Refuses an agent whose copy is read for a discard that goes on.
    pub(in super::super) fn not_apart(held: &Held, id: &str) -> Result<(), Refusal> {
        match held.apart.contains(id) {
            true => Err(failed(READING)),
            false => Ok(()),
        }
    }

    /// Discards an agent as [`AgentCaps::discarded`] does. Of changes the owner could not be shown,
    /// which an empty `shown` says, the copy is read and its large files are moved while every other
    /// agent goes on, and before anything is deleted the copy is read once more.
    pub(in super::super) fn discard_of(
        &self,
        id: &str,
        shown: &str,
        without: Option<&[String]>,
    ) -> Result<(), Refusal> {
        let deciding = self.reads.deciding(id, shown)?;
        let mut held = self.held();
        if !shown.is_empty() {
            return self.discarded(&mut held, id, shown, without);
        }
        self.may_discard(&mut held, id, shown)?;
        let record = Self::record(&held, id)?;
        let ignored = Ignored::open(&record).map_err(failed)?;
        held.apart.insert(id.to_owned());
        drop(held);
        let _apart = Apart { caps: self, id };
        drop(deciding);
        let git = self.git(&record.root);
        let turn = self.reads.turn();
        let rest = self.rest(&git, &record, &ignored).map_err(failed);
        drop(turn);
        at("copy read");
        let done = rest.and_then(|rest| {
            if rest.lost.is_empty() {
                return Err(failed(READING));
            }
            let _still = self.reads.changing(Some(id))?;
            let mut held = self.held();
            super::open(&Self::record(&held, id)?)?;
            let lost = git.within(git.limits.copy_within, || {
                Self::unmoved(&git, &record, &rest)?;
                Ok(Self::left_out(&git, &record, &ignored, &rest))
            });
            let lost = lost.map_err(failed)?;
            let removed = self.discard_rest(&mut held, id, &rest, lost, without)?;
            Ok((rest.part, removed))
        });
        match done {
            Ok((part, removed)) => {
                ignored.dropped(part);
                removed
            }
            Err(refused) => {
                self.back(&ignored, &record);
                Err(refused)
            }
        }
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
                Ok((snapshot, _)) => return Ok(Rest::whole(snapshot, head)),
                Err(UNREAD) => {}
                Err(code) => return Err(code),
            }
            let files = large(&ignored.copy);
            let mut lost: Lost = files.iter().map(|path| loss(path)).collect();
            let (part, seen) = beside(git, record, ignored, &files);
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

    /// Refuses a copy that is not the one that was read without its large files.
    fn unmoved(git: &Git<'_>, record: &Record, rest: &Rest) -> Result<(), &'static str> {
        let Some(seen) = &rest.seen else {
            return Ok(());
        };
        match staged_with(git, record, &seen.last_read) {
            Ok(tree) if tree == seen.tree => Ok(()),
            Err(code) if of_copy(code) != UNREAD => Err(code),
            _ => Err(MOVED),
        }
    }

    /// The refusal of a copy, which for one git did not read whole has the large files in it
    /// held as what a discard cannot keep. Inputs: what is held, the record and the code.
    pub(super) fn unread(held: &mut Held, record: &Record, code: &'static str) -> Refusal {
        if code == UNREAD {
            named(held, record, losses(record));
        }
        failed(code)
    }

    /// The refusal of a read, as [`AgentCaps::unread`], that looks for the large files before it
    /// takes hold of the agents. Inputs: the record and the code.
    pub(in super::super) fn unread_by_read(&self, record: &Record, code: &'static str) -> Refusal {
        if code == UNREAD {
            let losses = losses(record);
            named(&mut self.held(), record, losses);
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

/// The large files in an agent's copy.
fn losses(record: &Record) -> Lost {
    let copy = Below::open(&AgentCaps::worktree(record));
    let found = copy.map(|copy| large(&copy)).unwrap_or_default();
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
