use std::collections::VecDeque;

use sdk::Refusal;

use super::super::git::{FAILED, Git};
use super::super::records::Record;
use super::super::{AgentCaps, Held, failed};
use super::below::{Below, Stood};
use super::ignored::Ignored;
use super::left_lock::LOCKED;

/// The refusal of a copy git did not read whole.
pub(in super::super) const UNREAD: &str = "agents_copy_unread";

/// The size from which git holds a file whole no longer, and from which one is named as what
/// may keep git from reading a copy.
const LARGE: u64 = 512 << 20;

/// The most entries of a copy that are looked at for large files.
const LOOKED_AT_MAX: usize = 200_000;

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

/// The line the owner reads of a large file.
pub(super) fn line(path: &[u8]) -> String {
    let path = String::from_utf8_lossy(path);
    format!("{path} (larger than 512 MB)")
}

/// What a discard keeps of a copy whose changes could not be shown.
pub(super) struct Rest {
    /// The commit that keeps the changes.
    pub(super) snapshot: String,
    /// What it does not keep, each with why. None when git read the copy whole.
    pub(super) lost: Vec<String>,
    /// The part the large files are in.
    pub(super) part: Option<u32>,
}

impl Rest {
    /// A copy that was read whole. Input: the commit that keeps its changes.
    pub(super) fn whole(snapshot: String) -> Self {
        Self {
            snapshot,
            lost: Vec::new(),
            part: None,
        }
    }
}

impl AgentCaps {
    /// Commits what git can read of a copy whose changes could not be shown: all of it, else
    /// everything beside the large files, which are moved out of the copy with those git tracks
    /// put back as they were last read, else nothing after the agent's last commit. Inputs: the
    /// git, the record and its files outside the copy. Output: what is kept, or the failure with
    /// every file back in the copy.
    pub(super) fn rest(
        &self,
        git: &Git<'_>,
        record: &Record,
        ignored: &Ignored,
    ) -> Result<Rest, &'static str> {
        match Self::agent_snapshot(git, record) {
            Ok((snapshot, _)) => return Ok(Rest::whole(snapshot)),
            Err(UNREAD) => {}
            Err(code) => return Err(code),
        }
        let (part, mut lost) = ignored.large_aside(git, record);
        let snapshot = match Self::agent_snapshot(git, record) {
            Ok((snapshot, _)) => snapshot,
            Err(UNREAD) => {
                let what = match record.own_branch {
                    true => "Every change the agent made to files",
                    false => "Every change since the agent's last commit",
                };
                lost.push(format!("{what} (Git could not read the copy)"));
                Self::shared_head(record).unwrap_or_else(|| record.base.clone())
            }
            Err(code) => {
                self.back(ignored, record);
                return Err(code);
            }
        };
        Ok(Rest {
            snapshot,
            lost,
            part,
        })
    }

    /// The refusal of a copy, which for one git did not read whole has the large files in it
    /// held as what a discard cannot keep. Inputs: what is held, the record and the code.
    pub(super) fn unread(held: &mut Held, record: &Record, code: &'static str) -> Refusal {
        if code == UNREAD {
            named(held, record, lines(record));
        }
        failed(code)
    }

    /// The refusal of a read, as [`AgentCaps::unread`], that looks for the large files before it
    /// takes hold of the agents. Inputs: the record and the code.
    pub(in super::super) fn unread_by_read(&self, record: &Record, code: &'static str) -> Refusal {
        if code == UNREAD {
            let lines = lines(record);
            named(&mut self.held(), record, lines);
        }
        failed(code)
    }
}

/// The lines of the large files in an agent's copy.
fn lines(record: &Record) -> Vec<String> {
    let copy = Below::open(&AgentCaps::worktree(record));
    let found = copy.map(|copy| large(&copy)).unwrap_or_default();
    found.iter().map(|path| line(path)).collect()
}

/// Holds the lines of an agent's large files, unless what is held names them all and more.
fn named(held: &mut Held, record: &Record, lines: Vec<String>) {
    let known = held.unkept.entry(record.id.clone()).or_default();
    if !lines.iter().all(|line| known.contains(line)) {
        *known = lines;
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
