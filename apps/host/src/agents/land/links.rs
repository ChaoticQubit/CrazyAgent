use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::ops::ControlFlow;

use landing::{Verb, tree};

use super::super::AgentCaps;
use super::super::git::Git;
use super::super::records::Record;
use super::ignored;
use super::large::UNREAD;
use super::lost::{self, Loss, Lost};
use super::way::Way;
use kernel_storage::folder::{Below, Stood};

/// The refusal of an accept that would leave files or commits behind in the agent's copy.
pub(super) const LEAVES: &str = "agents_accept_leaves_files";

/// The most entries of the folders of links that one look goes through.
const LOOKED_AT_MAX: usize = 200_000;

/// The mode of a link in an index, and that of a folder whose links an index does not name.
const LINK: u32 = 0o160_000;
const FOLDER: u32 = 0o040_000;

/// What a listing of a tree starts the line of a link with.
const LINK_LINE: &[u8] = b"160000 ";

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

/// The code of an agent's copy whose folders cannot be opened or looked at.
const UNREADABLE: &str = "agents_copy_unreadable";

/// Whether the index an agent's copy was staged in may hold a link, told from its bytes alone so that
/// a copy without one costs no git run.
fn may_hold(git: &Git<'_>) -> bool {
    git.index_may_hold(|index| {
        let modes = [LINK, FOLDER].map(u32::to_be_bytes);
        index
            .windows(4)
            .any(|mode| modes.iter().any(|of| mode == of))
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
    if !may_hold(git) {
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
    if !may_hold(git) {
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

/// The folders with a repository an accept does not take, in most of them since git holds a link in
/// place of each.
#[derive(Debug, Default)]
pub(super) struct Behind {
    /// Those of links the change makes or moves, and those with files git does not look at.
    pub(super) left: Vec<Vec<u8>>,
    /// The repositories the project's own links are checked out as.
    pub(super) checked_out: Vec<Vec<u8>>,
    /// The folders whose files it takes as any others, but not the repository that is there with them.
    pub(super) beside: Vec<Vec<u8>>,
}

/// What an accept leaves in an agent's copy, refused as unread when it takes longer than the
/// reads of a copy may. Inputs: the git, the record and the tree accepted.
pub(super) fn behind(git: &Git<'_>, record: &Record, tree: &str) -> Result<Behind, &'static str> {
    let read = git.within(git.limits.copy_within, || {
        let mut behind = Behind::default();
        if may_hold(git) {
            of_links(git, record, tree, &mut behind)?;
        }
        behind.beside = beside(git, record)?;
        if git.over() {
            return Err(UNREAD);
        }
        Ok(behind)
    });
    read.map_err(|code| if git.cut() { UNREAD } else { code })
}

/// Adds the folders git holds a link for. Inputs: the git, the record, the tree accepted and what is
/// added to. Output: done, or the failure.
fn of_links(
    git: &Git<'_>,
    record: &Record,
    tree: &str,
    behind: &mut Behind,
) -> Result<(), &'static str> {
    let links = of(git, tree)?;
    if links.is_empty() {
        return Ok(());
    }
    let base = of(git, &record.base)?;
    let mut look = Look::new(git, record).map_err(|_| UNREADABLE)?;
    for (path, commit) in links {
        match look.inside(&path) {
            Inside::Nothing => {}
            Inside::Repository if base.get(&path) == Some(&commit) => {
                behind.checked_out.push(path);
            }
            Inside::Repository | Inside::Files | Inside::Unlooked => behind.left.push(path),
        }
    }
    Ok(())
}

/// The folders whose files an accept takes though a repository is there, but for closed ones, which
/// git took nothing out of either. Inputs: the git the copy was staged with and the record. Output:
/// them, or the failure.
fn beside(git: &Git<'_>, record: &Record) -> Result<Vec<Vec<u8>>, &'static str> {
    let folders = git.staged_folders(record.base.len() / 2).ok_or(UNREAD)?;
    let copy = Below::open(&AgentCaps::worktree(record)).map_err(|_| UNREADABLE)?;
    let mut way = Way::new(&copy);
    let mut beside = Vec::new();
    for folder in folders {
        if git.over() {
            return Err(UNREAD);
        }
        match way.stood(&[&folder, &b"/.git"[..]].concat()) {
            Ok(Stood::Nothing) => {}
            Ok(_) => beside.push(folder),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {}
            Err(_) => return Err(UNREADABLE),
        }
    }
    Ok(beside)
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;
