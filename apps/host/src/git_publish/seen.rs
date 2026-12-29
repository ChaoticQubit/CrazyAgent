//! What a look at a project saw: the branch, the commit it is at, and the name, kind and bytes
//! of every file a publish would take, with one digest of it all.

use std::collections::BTreeMap;

use sha2::{Digest as _, Sha256};

use super::commit::{NESTED, Project};
use super::confined::Work;
use super::files::{self, FIRST_BRANCH, Repository};
use super::ignores;
use super::scan::{FILES_MAX, TOO_LARGE};
use super::take::{CHANGED, Folders, Mark, UNREADABLE};

/// What was seen of a project.
pub(super) struct Seen {
    branch: String,
    head: Option<String>,
    files: BTreeMap<Vec<u8>, Mark>,
}

impl Seen {
    /// What is seen of a project before its files. Input: its repository, none for a folder
    /// that gets one on its first branch.
    pub(super) fn of(repository: Option<&Repository>) -> Self {
        let first = || FIRST_BRANCH.to_owned();
        Self {
            branch: repository.map_or_else(first, |repository| repository.branch.clone()),
            head: repository.and_then(|repository| repository.head.clone()),
            files: BTreeMap::new(),
        }
    }

    /// Sixty-four hex digits that are the same only for the same branch, commit and files.
    pub(super) fn digest(&self) -> String {
        let mut all = Sha256::new();
        let mut add = |part: &[u8]| {
            all.update((part.len() as u64).to_be_bytes());
            all.update(part);
        };
        add(self.branch.as_bytes());
        add(self.head.as_deref().unwrap_or_default().as_bytes());
        for (path, mark) in &self.files {
            add(path);
            add(mark.mode.as_bytes());
            add(&mark.hash);
        }
        let digest = all.finalize();
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

/// The paths of a listing that a publish of the whole folder takes. Inputs: the listing and
/// whether the docs go too. Output: them, or the refusal for a repository inside the project or
/// too many files.
pub(super) fn whole(listing: &[u8], docs: bool) -> Result<Vec<&[u8]>, &'static str> {
    let paths: Vec<&[u8]> = listing
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty() && !ignores::private(path, docs))
        .collect();
    if paths.iter().any(|path| path.ends_with(b"/")) {
        return Err(NESTED);
    }
    if paths.len() > FILES_MAX {
        return Err(TOO_LARGE);
    }
    Ok(paths)
}

/// Whether a refusal says only that a file cannot be taken as things are.
fn untakable(code: &str) -> bool {
    [NESTED, TOO_LARGE, CHANGED, UNREADABLE].contains(&code)
}

/// Marks the files a publish writes, as they are now. One that is no plain file or link counts
/// as absent. Inputs: the project's folders and what was seen, which gets them.
pub(super) fn mark_written(folders: &mut Folders<'_>, seen: &mut Seen) {
    for path in files::WRITTEN {
        if let Ok(Some(mark)) = folders.mark(path.as_bytes()) {
            seen.files.insert(path.as_bytes().to_vec(), mark);
        }
    }
}

/// Reads what a publish would take now: every file of a listing, or with the owner's history
/// only those a publish writes. Inputs: the work, the project and its repository, whether it
/// has history, the listing and whether the docs go too. Output: it, none while some file
/// cannot be taken, or the refusal.
pub(super) fn look(
    work: &Work<'_>,
    project: &Project,
    repository: Option<&Repository>,
    listing: Option<&[u8]>,
    docs: bool,
) -> Result<Option<Seen>, &'static str> {
    let mut seen = Seen::of(repository);
    let mut folders = Folders::new(project.top());
    let Some(listing) = listing else {
        mark_written(&mut folders, &mut seen);
        return Ok(Some(seen));
    };
    let Ok(paths) = whole(listing, docs) else {
        return Ok(None);
    };
    for path in paths {
        if let Some(code) = work.give_up() {
            return Err(code);
        }
        match folders.mark(path) {
            Ok(Some(mark)) => seen.files.insert(path.to_vec(), mark),
            Ok(None) => return Ok(None),
            Err(code) if untakable(code) => return Ok(None),
            Err(code) => return Err(code),
        };
    }
    Ok(Some(seen))
}
