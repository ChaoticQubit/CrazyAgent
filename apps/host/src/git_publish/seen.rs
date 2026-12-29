//! What a look at a project saw: the branch, the commit it is at, and the name, kind and bytes
//! of every file a publish would take. An approval holds for that alone, so the digest of it is
//! compared before the project is written to and again on the bytes that are committed.

use std::collections::BTreeMap;

use sdk::generated::git_publish::Prepared;
use sha2::{Digest as _, Sha256};

use super::commit::{MOVED, NESTED, Project, has_history, listed};
use super::confined::Work;
use super::files::{self, Choices, FIRST_BRANCH, Repository};
use super::scan::{FILES_MAX, TOO_LARGE};
use super::take::{CHANGED, Folders, Mark, PLAIN, UNREADABLE};
use super::{GitPublish, ignores};

/// What was seen of a project.
pub(super) struct Seen {
    branch: String,
    head: Option<String>,
    pub files: BTreeMap<Vec<u8>, Mark>,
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

fn hash_of(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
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
pub(super) fn mark_written(folders: &mut Folders<'_>, seen: &mut Seen, but: &[&str]) {
    for path in files::WRITTEN.iter().filter(|path| !but.contains(path)) {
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
        mark_written(&mut folders, &mut seen, &[]);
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

/// What a project holds once the approved files are written: what was seen before, less what
/// the new lines leave out, with the written files as they were written. Inputs: the work, the
/// project, what was seen, whether it has history, the files written and whether the docs go
/// too. Output: it, none when the lines let in a file that was not seen, or the refusal.
fn after(
    work: &Work<'_>,
    project: &Project,
    before: &Seen,
    history: bool,
    written: &[(&'static str, Vec<u8>)],
    docs: bool,
) -> Result<Option<Seen>, &'static str> {
    let repository = project.repository()?.ok_or(MOVED)?;
    let mut seen = Seen::of(Some(&repository));
    if seen.branch != before.branch || seen.head != before.head {
        return Err(MOVED);
    }
    let listing = match history {
        true => None,
        false => match listed(work, project, Some(&repository)) {
            Err(TOO_LARGE) => return Ok(None),
            listing => Some(listing?),
        },
    };
    let paths = match &listing {
        None => files::WRITTEN.iter().map(|path| path.as_bytes()).collect(),
        Some(listing) => match whole(listing, docs) {
            Ok(paths) => paths,
            Err(_) => return Ok(None),
        },
    };
    for path in paths {
        let old = before.files.get(path);
        let new = written.iter().find(|(name, _)| name.as_bytes() == path);
        let mark = match new.map(|(_, bytes)| hash_of(bytes)) {
            Some(hash) if old.is_none_or(|old| old.hash != hash) => {
                Some(Mark { mode: PLAIN, hash })
            }
            _ => old.cloned(),
        };
        match mark {
            Some(mark) => seen.files.insert(path.to_vec(), mark),
            None if history => None,
            None => return Ok(None),
        };
    }
    Ok(Some(seen))
}

/// Writes the approved lines and files into a project that is still as the owner saw it.
/// Inputs: the provider, the project, the lines, the choices and the digest of what was seen,
/// none when not every file could be read then. Output: the paths that hold what was asked for
/// and the digest of what a commit would now take, none when that holds a file nobody was
/// shown; or the refusal, with nothing written when the project changed since.
pub(super) fn prepare(
    publish: &GitPublish<'_>,
    project: &str,
    lines: &str,
    choices: &Choices,
    approved: Option<&str>,
) -> Result<Prepared, &'static str> {
    files::approved(lines)?;
    let project = Project::open(publish, project)?;
    let ignored = files::gitignore(project.top())?;
    let mut known = None;
    if let Some(approved) = approved {
        let repository = project.repository()?;
        let work = Work::new(publish, &project.path)?;
        let history = has_history(&work, &project, repository.as_ref())?;
        let listing = match history {
            true => None,
            false => match listed(&work, &project, repository.as_ref()) {
                Err(TOO_LARGE) => return Err(MOVED),
                listing => Some(listing?),
            },
        };
        let seen = look(
            &work,
            &project,
            repository.as_ref(),
            listing.as_deref(),
            choices.docs,
        )?;
        let seen = seen.filter(|seen| seen.digest() == approved).ok_or(MOVED)?;
        let same = |mark: &Mark| mark.hash == hash_of(ignored.as_bytes());
        if !seen.files.get(files::GITIGNORE.as_bytes()).is_none_or(same) {
            return Err(MOVED);
        }
        known = Some((work, seen, history));
    }
    publish.reached("compared");
    let written = files::prepare(project.top(), &ignored, lines, choices)?;
    let digest = match known {
        Some((work, seen, history)) => {
            after(&work, &project, &seen, history, &written, choices.docs)?
        }
        None => None,
    };
    Ok(Prepared {
        written: written.into_iter().map(|(path, _)| path.into()).collect(),
        digest: digest.map(|seen| seen.digest()),
    })
}
