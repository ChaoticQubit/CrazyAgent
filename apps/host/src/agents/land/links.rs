use std::collections::BTreeMap;
use std::io::{BufReader, Read};
use std::ops::ControlFlow;

use landing::{Verb, tree};

use super::super::AgentCaps;
use super::super::git::Git;
use super::super::records::Record;
use super::ignored;
use super::large::UNREAD;
use super::lost::{self, Loss, Lost};
use crate::plain_file;
use kernel_storage::folder::Below;

/// The refusal of an accept that would leave files or commits behind in the agent's copy.
pub(super) const LEAVES: &str = "agents_accept_leaves_files";

/// The most entries of the folders of links that one look goes through.
const LOOKED_AT_MAX: usize = 200_000;

/// The mode of a link in an index, and that of a folder whose links an index does not name.
const LINK: u32 = 0o160_000;
const FOLDER: u32 = 0o040_000;

/// What a listing of a tree starts the line of a link with.
const LINK_LINE: &[u8] = b"160000 ";

/// What the name of a file an index leaves some of its entries to starts with.
const SHARED: &[u8] = b"sharedindex.";

/// The folders git holds as a link to a commit of another repository, each with that commit.
type Links = BTreeMap<Vec<u8>, String>;

/// What stands in the folder of a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Inside {
    Nothing,
    /// Files, in a folder that is no repository.
    Files,
    /// A repository, or what cannot be looked at.
    Repository,
    /// Only folders as far as it was looked, which was not all the way.
    Unlooked,
}

/// The links of a tree or of a commit's.
fn of(git: &Git<'_>, tree: &str) -> Result<Links, &'static str> {
    let tree = tree.to_owned();
    let link = |line: &[u8]| line.starts_with(LINK_LINE);
    let out = git.sifted(&Verb::Links { tree }, link)?;
    let links = tree::links(&out)?.into_iter();
    Ok(links
        .map(|(path, commit)| (path.to_vec(), commit.to_owned()))
        .collect())
}

/// Whether the index of an agent's copy may hold a link, told from its bytes alone so that a copy
/// without one costs no git run. One that cannot be read may.
fn may_hold(record: &Record) -> bool {
    let gitdir = AgentCaps::lease(record).gitdir;
    let whole = Below::open(&gitdir).and_then(|folder| folder.names(b""));
    if !whole.is_ok_and(|names| !names.iter().any(|(name, _)| name.starts_with(SHARED))) {
        return true;
    }
    let Ok(index) = plain_file::opened(&gitdir.join("index")) else {
        return true;
    };
    let mut last = u32::MAX;
    BufReader::new(index).bytes().any(|byte| {
        let Ok(byte) = byte else {
            return true;
        };
        last = last << 8 | u32::from(byte);
        last == LINK || last == FOLDER
    })
}

/// A look into the folders of links that goes through at most [`LOOKED_AT_MAX`] entries, until
/// the time of the git it is for is over.
struct Look<'a> {
    copy: Below,
    left: usize,
    git: &'a Git<'a>,
}

impl<'a> Look<'a> {
    fn new(git: &'a Git<'a>, record: &Record) -> std::io::Result<Self> {
        let copy = Below::open(&AgentCaps::worktree(record))?;
        let left = LOOKED_AT_MAX;
        Ok(Self { copy, left, git })
    }

    fn inside(&mut self, path: &[u8]) -> Inside {
        if self.git.over() {
            return Inside::Unlooked;
        }
        let top = match self.copy.below(path) {
            Ok(Some(top)) => top,
            Ok(None) => return Inside::Nothing,
            Err(_) => return Inside::Repository,
        };
        let over = || self.git.over();
        let walked = top.walk(&mut self.left, &over, |folder, entries| {
            let Ok(entries) = entries else {
                return ControlFlow::Break(Inside::Repository);
            };
            let own = |(name, _): &(Vec<u8>, bool)| name.eq_ignore_ascii_case(b".git");
            if folder.is_empty() && entries.iter().any(own) {
                return ControlFlow::Break(Inside::Repository);
            }
            if entries.iter().any(|(_, is_folder)| !is_folder) {
                return ControlFlow::Break(Inside::Files);
            }
            ControlFlow::Continue(entries.iter().map(|(name, _)| name.clone()).collect())
        });
        match walked {
            ControlFlow::Break(inside) => inside,
            ControlFlow::Continue(true) => Inside::Nothing,
            ControlFlow::Continue(false) => Inside::Unlooked,
        }
    }
}

/// The entries that take each link out of the index of an agent's copy that the agent's base does
/// not have and whose folder holds files and is no repository, so that git takes its files as any
/// others. Inputs: the git, the record and the tree of the copy as git staged it. Output: the
/// entries, or the failure, which is that the copy is unread when the time was over first.
pub(super) fn outgrown(
    git: &Git<'_>,
    record: &Record,
    tree: &str,
) -> Result<Vec<u8>, &'static str> {
    if !may_hold(record) {
        return Ok(Vec::new());
    }
    let mut links = of(git, tree)?;
    let Ok(mut look) = Look::new(git, record) else {
        return Ok(Vec::new());
    };
    links.retain(|path, _| look.inside(path) == Inside::Files);
    if git.over() {
        return Err(UNREAD);
    }
    if links.is_empty() {
        return Ok(Vec::new());
    }
    let base = of(git, &record.base)?;
    links.retain(|path, _| !base.contains_key(path));
    let entry = |(path, commit): (&Vec<u8>, &String)| {
        let none = "0".repeat(commit.len());
        [format!("0 {none}\t").as_bytes(), path, b"\0"].concat()
    };
    Ok(links.iter().flat_map(entry).collect())
}

/// The folders of links that are no repository and hold files, or were not all looked through,
/// which git does not look at and a discard does not keep. Inputs: the git, the record and the tree or commit of what it keeps.
pub(super) fn unlooked(git: &Git<'_>, record: &Record, tree: &str) -> Lost {
    if !may_hold(record) {
        return Lost::new();
    }
    let (Ok(links), Ok(mut look)) = (of(git, tree), Look::new(git, record)) else {
        return Lost::from([Loss::unseen()]);
    };
    let filled = links
        .keys()
        .filter(|path| matches!(look.inside(path), Inside::Files | Inside::Unlooked));
    filled.map(|path| Loss::of_link(path)).collect()
}

/// Whether an agent's copy holds repositories, or files git does not look at, or not all of it
/// could be looked through for them. Inputs: the git, the record and the tree of the copy.
pub(in super::super) fn holds_apart(git: &Git<'_>, record: &Record, tree: &str) -> bool {
    let Ok(copy) = Below::open(&AgentCaps::worktree(record)) else {
        return true;
    };
    let ignored = ignored::listed(git, record, &copy).unwrap_or_default();
    !unlooked(git, record, tree).is_empty()
        || !lost::repositories(&copy, &ignored, || git.over()).is_empty()
}

/// The folders whose files and commits an accept does not take, since git holds a link in place
/// of each.
#[derive(Debug, Default)]
pub(super) struct Behind {
    /// Those of links the change makes or moves, and those with files git does not look at.
    pub(super) left: Vec<Vec<u8>>,
    /// The repositories the project's own links are checked out as.
    pub(super) checked_out: Vec<Vec<u8>>,
}

/// What an accept leaves in an agent's copy, refused as unread when it takes longer than the
/// reads of a copy may. Inputs: the git, the record and the tree accepted.
pub(super) fn behind(git: &Git<'_>, record: &Record, tree: &str) -> Result<Behind, &'static str> {
    let mut behind = Behind::default();
    if !may_hold(record) {
        return Ok(behind);
    }
    let read = git.within(git.limits.copy_within, || {
        let links = of(git, tree)?;
        if links.is_empty() {
            return Ok(behind);
        }
        let base = of(git, &record.base)?;
        let mut look = Look::new(git, record).map_err(|_| "agents_copy_unreadable")?;
        for (path, commit) in links {
            match look.inside(&path) {
                Inside::Nothing => {}
                Inside::Repository if base.get(&path) == Some(&commit) => {
                    behind.checked_out.push(path);
                }
                Inside::Repository | Inside::Files | Inside::Unlooked => behind.left.push(path),
            }
        }
        if git.over() {
            return Err(UNREAD);
        }
        Ok(behind)
    });
    read.map_err(|code| if git.cut() { UNREAD } else { code })
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;
