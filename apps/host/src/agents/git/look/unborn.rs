use std::collections::BTreeSet;
use std::io::{self, Read as _};

use kernel_storage::folder::{Below, Stood};
use landing::write::STAGED_PARTLY;
use landing::{Lease, Verb};

use super::super::{Git, Ran};
use super::names;
use crate::agents::land::large::UNREAD;
use crate::agents::land::steps::at;

/// The name of a file no copy has. An index that holds it in a folder has git take the files there as
/// any others, and git drops it from the index as it stages them.
const NO_FILE: &[u8] = b".crazyagent-no-file";

/// The most bytes the folders of the names of one index take, more than a folder for each of a million
/// files does.
const FOLDER_BYTES_MAX: usize = 256 << 20;

/// How often git is run again at the most to look into repositories it found in those it looked into.
const ROUNDS_MAX: usize = 8;

/// The most bytes of a repository's `HEAD` that are read.
const HEAD_BYTES_MAX: u64 = 4096;

/// What stands now in a folder that was a repository without a commit.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Now {
    /// No repository.
    Plain,
    Unborn,
    /// One that has a commit, or may have.
    Other,
}

/// The branch a `HEAD` is for, read with the blanks git takes. Input: its bytes. Output: where the
/// branch is in the git folder, none for a `HEAD` that may have a commit without it.
fn branch(head: &[u8]) -> Option<&[u8]> {
    let branch = head.strip_prefix(b"ref:")?.trim_ascii();
    let is_odd = |byte: &u8| *byte <= b' ' || *byte == 0x7f;
    let is_whole = head.len() as u64 <= HEAD_BYTES_MAX && !head.contains(&0x0c);
    let is_plain = branch.starts_with(b"refs/") && !branch.iter().any(is_odd);
    (is_whole && is_plain).then_some(branch)
}

/// Looks at a folder that was a repository without a commit. Inputs: the copy and the path of the
/// folder. Output: what stands there, or the failure.
pub(super) fn now(copy: &Below, folder: &[u8]) -> io::Result<Now> {
    let of = |name: &[u8]| [folder, b"/.git", name].concat();
    match copy.stood(&of(b""))? {
        Stood::Nothing => return Ok(Now::Plain),
        Stood::Thing(_) => return Ok(Now::Other),
        Stood::Folder(_) => {}
    }
    let mut head = Vec::new();
    if let Some(file) = copy.file(&of(b"/HEAD"))? {
        file.take(HEAD_BYTES_MAX + 1).read_to_end(&mut head)?;
    }
    let Some(branch) = branch(&head) else {
        return Ok(Now::Other);
    };
    let branch = [b"/", branch].concat();
    for place in [&branch[..], b"/packed-refs", b"/reftable", b"/commondir"] {
        if copy.stood(&of(place))? != Stood::Nothing {
            return Ok(Now::Other);
        }
    }
    Ok(Now::Unborn)
}

impl Git<'_> {
    /// Runs a verb that stages all of a copy. The files of a repository in an agent's copy that has no
    /// commit yet, which git neither takes nor holds a link for, are staged as any others: git names
    /// such repositories once all else is staged, and is run again to look into them. One it names
    /// again holds nothing it could stage, and is looked into once more for those in it, which are
    /// named only so. Git is run once more where it could not stage something else, which may have been there for a moment. Inputs: the
    /// lease of the copy and the verb. Output: how the last run ended, or the failure, which is
    /// [`UNREAD`] past [`ROUNDS_MAX`] runs and where git left an entry in the index that only had it look
    /// into a folder.
    pub(in super::super) fn staged_whole(
        &self,
        lease: &Lease,
        verb: &Verb,
    ) -> Result<Ran, &'static str> {
        let mut folders = BTreeSet::new();
        let mut ran = self.run(verb)?;
        let (mut again, mut rounds, mut put) = (true, 0, None);
        while ran.code == STAGED_PARTLY && self.is_of_agent(&lease.gitdir) {
            let known = folders.len();
            let mut left = self.left_out(lease)?;
            if left.iter().any(|folder| folders.contains(folder)) {
                put = self.looks_into(lease, &folders, put)?;
                left.append(&mut self.left_out(lease)?);
            }
            folders.append(&mut left);
            if folders.len() == known && !std::mem::take(&mut again) {
                break;
            }
            if rounds == ROUNDS_MAX {
                return Err(UNREAD);
            }
            rounds += 1;
            put = self.looks_into(lease, &folders, put)?;
            at("repository named");
            ran = self.run(verb)?;
        }
        if let Some(look) = self.look.borrow_mut().as_mut() {
            let left = |put: String| names::holds(&look.parts, &put, NO_FILE) != Some(false);
            if put.is_some_and(left) {
                return Err(UNREAD);
            }
            look.unborn.append(&mut folders);
        }
        Ok(ran)
    }

    /// The folders git names as new and does not look into, since a repository is there. Input: the
    /// lease of the copy. Output: them, or the failure.
    fn left_out(&self, lease: &Lease) -> Result<BTreeSet<Vec<u8>>, &'static str> {
        let lease = lease.clone();
        let new = self.output(&Verb::Untracked { lease })?;
        let new = new.split(|byte| *byte == 0);
        Ok(new
            .filter_map(|path| Some(path.strip_suffix(b"/")?.to_vec()))
            .collect())
    }

    /// Has git take the files in some folders of an agent's copy as any others, though a repository is
    /// there. Inputs: the lease of the copy, the folders and the object of such entries that were put
    /// in its index before, if any. Output: the object of the entries that are put in the index for it,
    /// none without a folder, or the failure.
    pub(super) fn looks_into(
        &self,
        lease: &Lease,
        folders: &BTreeSet<Vec<u8>>,
        had: Option<String>,
    ) -> Result<Option<String>, &'static str> {
        if folders.is_empty() {
            return Ok(None);
        }
        let lease = || lease.clone();
        let any = match had {
            Some(any) => any,
            None => self.id(&Verb::WriteTree { lease: lease() })?,
        };
        let start = format!("100644 {any} 0\t");
        let entry = |folder: &Vec<u8>| [start.as_bytes(), folder, b"/", NO_FILE, b"\0"].concat();
        let entries: Vec<u8> = folders.iter().flat_map(entry).collect();
        let put = self.told(&Verb::IndexInfo { lease: lease() }, &entries);
        put.map(|_| Some(any))
    }

    /// The folders in which a look took files as any others, or had taken them before it: those with
    /// something in the index as the look began or as it is now, and those with a repository without a
    /// commit. Input: the bytes an object id takes. Output: them, sorted, or none without a look, for
    /// an index that cannot be read or where its names or their folders take too much.
    pub(crate) fn staged_folders(&self, id: usize) -> Option<BTreeSet<Vec<u8>>> {
        let look = self.look.borrow();
        let look = look.as_ref()?;
        let unborn = look.unborn.iter();
        let unborn = unborn.map(|folder| size_of::<Vec<u8>>() + folder.len());
        let left = FOLDER_BYTES_MAX.checked_sub(unborn.sum())?;
        let mut folders = look.unborn.clone();
        for parts in [&look.own, &look.parts] {
            let listed = names::listed(parts, id, &mut names::NAMES_BYTES_MAX.clone())?;
            names::add_folders(&mut folders, &listed, &mut left.clone())?;
        }
        Some(folders)
    }
}

#[cfg(test)]
#[path = "unborn_tests.rs"]
mod tests;
