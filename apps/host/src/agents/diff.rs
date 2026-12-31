use std::collections::HashMap;

use landing::diff::{
    self, DIFF_BYTES_MAX, FILES_MAX, FileDiff, FileStatus, LineKind, Page, Patch, RawChange, Status,
};
use landing::{LISTING_BYTES_MAX, PATH_BYTES_MAX, Verb};
use sdk::generated::agents::{
    ChangeList, ChangedFile, Diff, DiffFile, DiffLarge, DiffLink, DiffStatus,
};
use sdk::{LIST_ITEMS_MAX, Refusal};

use super::git::Git;
use super::reads::{Files, READING, Want};
use super::{AgentCaps, failed, rejected};

const LINK_MODE: u32 = 0o120_000;
const PROGRAM_MODE: u32 = 0o100_755;
const SUBMODULE_MODE: u32 = 0o160_000;

/// The most links, programs and submodules of a large change that are named with it.
const LARGE_NAMED_MAX: usize = 8;

/// What the owner read of a change before accepting it: every line, or for one the diff
/// cannot show whole, only the files' names.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Read {
    Whole,
    Names,
}

/// Whether the changes from `base` to `snapshot` are the ones the owner read, and in the way
/// `read` says. Inputs: the git, the base, the snapshot commit, its tree, the tree the diff
/// was read at and what was read. Output: nothing, `agents_changes_moved` for another tree,
/// `agents_changes_too_large` for names alone of a diff that must be read whole but cannot
/// be, or `agents_changes_shown_whole` for names alone of one that can.
pub(super) fn may_land(
    git: &Git<'_>,
    base: &str,
    snapshot: &str,
    tree: &str,
    shown: &str,
    read: Read,
) -> Result<(), &'static str> {
    if tree != shown {
        return Err("agents_changes_moved");
    }
    let out = git.patch(base, snapshot)?;
    match (shown_whole(&out)?.is_some(), read) {
        (true, Read::Whole) | (false, Read::Names) => Ok(()),
        (false, Read::Whole) => Err("agents_changes_too_large"),
        (true, Read::Names) => Err("agents_changes_shown_whole"),
    }
}

/// A patch that can be shown. Input: what git printed. Output: the patch, none for one too
/// large to be shown whole, or the failure of one that is not well formed.
pub(super) fn shown_whole(out: &[u8]) -> Result<Option<Patch<'_>>, &'static str> {
    if out.len() > DIFF_BYTES_MAX {
        return Ok(None);
    }
    diff::patch(out, false).map(|patch| (!patch.overflow).then_some(patch))
}

/// The page of a diff each file's lines start at, by the file's path.
fn parts(out: &[u8]) -> Result<HashMap<Vec<u8>, u32>, &'static str> {
    let mut parts = HashMap::new();
    if let Some(patch) = shown_whole(out)? {
        for page in diff::pages(&patch).iter().filter(|page| page.header) {
            let file = &patch.files[page.file as usize];
            if let Some(path) = file.new_path.as_ref().or(file.old_path.as_ref()) {
                parts.entry(path.clone()).or_insert(page.index);
            }
        }
    }
    Ok(parts)
}

impl AgentCaps {
    /// One page of the files an agent changed since its base, each with the page of the diff
    /// its lines start at, none while they are read or when they cannot be shown. The first
    /// page reads the files as they are now, a later one as they were last read. Inputs: the
    /// agent's id and the first file. Output: the page.
    pub(super) fn changed(&self, id: &str, after: u32) -> Result<ChangeList, Refusal> {
        let (_, found) = self.read_change(id, Want::Files, after == 0)?;
        let all = diff::raw(&found.files.listed).map_err(failed)?;
        let start = usize::try_from(after).ok().filter(|at| *at <= all.len());
        let start = start.ok_or_else(|| rejected("agents_after_invalid"))?;
        let parts = match &found.patch {
            Some(Ok(patch)) => parts(patch).map_err(failed)?,
            _ => HashMap::new(),
        };
        let files = all[start..].iter().take(LIST_ITEMS_MAX);
        Ok(ChangeList {
            files: files
                .map(|change| ChangedFile {
                    path: shown_path(change.path),
                    status: status_word(change.status).to_owned(),
                    part: parts.get(change.path).copied(),
                })
                .collect(),
            total: counted(all.len())?,
            cut: false,
        })
    }

    /// One page of an agent's diff since its base, uncommitted files included. `tree` names
    /// what was read while the changes can still be accepted, and is empty after that. A
    /// diff too large to show is `cut`: it names every file and holds no lines. The first
    /// page reads the files as they are now, a later one as they were last read.
    /// Inputs: the agent's id and the page. Output: the page.
    pub(super) fn diffed(&self, id: &str, after: u32) -> Result<Diff, Refusal> {
        let (record, found) = self.read_change(id, Want::Lines, after == 0)?;
        let out = found.patch.unwrap_or(Err(READING)).map_err(failed)?;
        let tree = found.files.tree.clone();
        if let Some(patch) = shown_whole(&out).map_err(failed)? {
            return page(&patch, tree, after);
        }
        let branch = if tree.is_empty() {
            None
        } else {
            let landing = Self::landing_of(&self.held.look(), &record.project)?;
            Some(landing.branch.unwrap_or(record.target))
        };
        names(&self.git(&record.root), &found.files, after, branch)
    }
}

fn status_word(status: Status) -> &'static str {
    match status {
        Status::Added => "added",
        Status::Deleted => "deleted",
        Status::Renamed(_) => "renamed",
        Status::Copied(_) => "copied",
        Status::Modified | Status::TypeChanged | Status::Unmerged | Status::Unknown => "modified",
    }
}

/// The files of a list in the order of their paths, a rename as the removal of one path and
/// the addition of another. Input: the list. Output: the files, or [`diff::TOO_LARGE`] for
/// more files or bytes of them than a list may hold.
fn apart(listed: Vec<RawChange<'_>>) -> Result<Vec<RawChange<'_>>, &'static str> {
    const FIELDS_BYTES: usize = 20;
    let mut all = Vec::with_capacity(listed.len());
    for change in listed {
        let (Status::Renamed(_), Some(old)) = (change.status, change.old_path) else {
            all.push(change);
            continue;
        };
        all.push(RawChange {
            status: Status::Deleted,
            path: old,
            old_path: None,
            new_mode: 0,
            new_oid: "",
            ..change
        });
        all.push(RawChange {
            status: Status::Added,
            old_path: None,
            old_mode: 0,
            old_oid: "",
            ..change
        });
    }
    let oid = all
        .first()
        .map_or(0, |change| change.old_oid.len().max(change.new_oid.len()));
    let bytes: usize = all
        .iter()
        .map(|change| FIELDS_BYTES + 2 * oid + change.path.len())
        .sum();
    if all.len() > FILES_MAX || bytes > LISTING_BYTES_MAX {
        return Err(diff::TOO_LARGE);
    }
    all.sort_by_key(|change| change.path);
    Ok(all)
}

/// One page of the names of every file that differs, for a diff too large to show. A rename
/// reads as a removal and an addition. Inputs: the git, the files read, the page and the
/// branch the change can go to, none once it cannot. Output: the page.
fn names(git: &Git<'_>, read: &Files, after: u32, branch: Option<String>) -> Result<Diff, Refusal> {
    let all = diff::raw(&read.listed).and_then(apart).map_err(failed)?;
    let total = all.len();
    let start = usize::try_from(after)
        .ok()
        .and_then(|page| page.checked_mul(LIST_ITEMS_MAX))
        .filter(|start| *start < total || *start == 0)
        .ok_or_else(|| rejected("agents_after_invalid"))?;
    let shown = &all[start..total.min(start + LIST_ITEMS_MAX)];
    let files = shown.iter().zip(targets(git, shown)).map(name_view);
    Ok(Diff {
        files: files.collect(),
        total: counted(total)?,
        cut: true,
        tree: read.tree.clone(),
        pages: counted(total.div_ceil(LIST_ITEMS_MAX))?,
        continued: false,
        lines: Vec::new(),
        large: branch.map(|branch| large(git, &all, branch)).transpose()?,
    })
}

fn counted(number: usize) -> Result<u32, Refusal> {
    u32::try_from(number).map_err(|_| failed("agents_git_failed"))
}

fn shown_path(path: &[u8]) -> String {
    String::from_utf8_lossy(path).into_owned()
}

fn name_view((change, leads_to): (&RawChange<'_>, Option<String>)) -> DiffFile {
    let path = shown_path(change.path);
    let status = match change.status {
        Status::Added => DiffStatus::Added,
        Status::Deleted => DiffStatus::Deleted,
        _ => DiffStatus::Modified,
    };
    DiffFile {
        old_path: (status == DiffStatus::Deleted).then(|| path.clone()),
        new_path: (status != DiffStatus::Deleted).then_some(path),
        status,
        old_mode: (change.old_mode != 0).then_some(change.old_mode),
        new_mode: (change.new_mode != 0).then_some(change.new_mode),
        similarity: None,
        binary: false,
        hunks: 0,
        leads_to,
    }
}

/// What a change too large to show holds that an owner should know of. Inputs: the git,
/// every changed file and the branch it goes to. Output: how many links, programs and
/// submodules it brings, and the first [`LARGE_NAMED_MAX`] of each.
fn large(git: &Git<'_>, all: &[RawChange<'_>], branch: String) -> Result<DiffLarge, Refusal> {
    let of = |mode: u32| all.iter().filter(move |change| change.new_mode == mode);
    let first = |mode: u32| of(mode).take(LARGE_NAMED_MAX);
    let named = |mode: u32| first(mode).map(|change| shown_path(change.path)).collect();
    let links: Vec<_> = first(LINK_MODE).copied().collect();
    let leads = targets(git, &links);
    let first_links = links.iter().zip(leads).map(|(change, leads_to)| DiffLink {
        path: shown_path(change.path),
        leads_to,
    });
    Ok(DiffLarge {
        branch,
        links: counted(of(LINK_MODE).count())?,
        first_links: first_links.collect(),
        programs: counted(of(PROGRAM_MODE).count())?,
        first_programs: named(PROGRAM_MODE),
        submodules: counted(of(SUBMODULE_MODE).count())?,
        first_submodules: named(SUBMODULE_MODE),
    })
}

/// Where the links among some changed files lead. Inputs: the git and the files. Output: for
/// each file its link's target, none for what is no link or could not be read.
fn targets(git: &Git<'_>, files: &[RawChange<'_>]) -> Vec<Option<String>> {
    let is_link = |change: &&RawChange<'_>| change.new_mode == LINK_MODE;
    let asked: String = files
        .iter()
        .filter(is_link)
        .fold(String::new(), |asked, link| asked + link.new_oid + "\n");
    let printed = if asked.is_empty() {
        Vec::new()
    } else {
        let told = git.told(&Verb::CatFileBatch, asked.as_bytes());
        told.unwrap_or_default()
    };
    let mut rest = &printed[..];
    let read = files.iter().map(|change| {
        let target = is_link(&change).then(|| blob(&mut rest, change.new_oid))??;
        Some(shown_path(target))
    });
    read.collect()
}

/// Takes one blob off what `cat-file --batch` printed. Inputs: what is left of it and the
/// blob's id. Output: its bytes, none when it is not next or is longer than a path can be.
fn blob<'a>(rest: &mut &'a [u8], oid: &str) -> Option<&'a [u8]> {
    let end = rest.iter().position(|byte| *byte == b'\n')?;
    let head = std::str::from_utf8(&rest[..end]).ok()?;
    let size = head.strip_prefix(oid)?.strip_prefix(" blob ")?;
    let start = end + 1;
    let stop = start.checked_add(size.parse().ok()?)?;
    let bytes = rest.get(start..stop)?;
    *rest = rest.get(stop..)?.strip_prefix(b"\n")?;
    (bytes.len() <= PATH_BYTES_MAX).then_some(bytes)
}

/// The page `after` of a patch. Inputs: the patch, the tree and the page. Output: the page,
/// or `agents_after_invalid` past the last one.
fn page(patch: &Patch<'_>, tree: String, after: u32) -> Result<Diff, Refusal> {
    let pages = diff::pages(patch);
    let at = usize::try_from(after).map_err(|_| rejected("agents_after_invalid"))?;
    if at >= pages.len() && at > 0 {
        return Err(rejected("agents_after_invalid"));
    }
    let shown = pages.get(at);
    let continued = shown.is_some_and(|shown| {
        pages
            .get(at + 1)
            .is_some_and(|next| next.file == shown.file)
    });
    Ok(Diff {
        files: shown
            .map(|shown| file_view(&patch.files[shown.file as usize]))
            .into_iter()
            .collect(),
        total: u32::try_from(patch.files.len()).map_err(|_| failed("agents_git_failed"))?,
        cut: false,
        tree,
        pages: u32::try_from(pages.len()).map_err(|_| failed("agents_git_failed"))?,
        continued,
        lines: shown.map_or_else(Vec::new, |shown| lines(patch, shown)),
        large: None,
    })
}

fn path_view(path: Option<&Vec<u8>>) -> Option<String> {
    path.map(|path| String::from_utf8_lossy(path).into_owned())
}

fn file_view(file: &FileDiff<'_>) -> DiffFile {
    DiffFile {
        old_path: path_view(file.old_path.as_ref()),
        new_path: path_view(file.new_path.as_ref()),
        status: match file.status {
            FileStatus::Added => DiffStatus::Added,
            FileStatus::Deleted => DiffStatus::Deleted,
            FileStatus::Modified => DiffStatus::Modified,
            FileStatus::Renamed => DiffStatus::Renamed,
            FileStatus::Copied => DiffStatus::Copied,
        },
        old_mode: file.old_mode,
        new_mode: file.new_mode,
        similarity: file.similarity.map(u16::from),
        binary: file.binary,
        hunks: u32::try_from(file.hunks.len()).unwrap_or(u32::MAX),
        leads_to: None,
    }
}

/// A page's lines, one per row: the mark (`@` for a hunk's header, a space, `+`, `-` or
/// `\`), then `!` for a clipped line or `.`, then the text.
fn lines(patch: &Patch<'_>, page: &Page) -> Vec<u8> {
    let file = &patch.files[page.file as usize];
    let mut out = Vec::new();
    let mut body = diff::page_lines(patch, page).into_iter();
    let mut put = |mark: u8, clipped: bool, text: &[u8]| {
        out.push(mark);
        out.push(if clipped { b'!' } else { b'.' });
        out.extend_from_slice(text);
        out.push(b'\n');
    };
    let heads: Vec<(usize, usize)> = match &page.part {
        Some(part) => vec![(part.hunk as usize, part.lines.len())],
        None => page
            .hunks
            .clone()
            .map(|at| (at as usize, file.hunks[at as usize].lines.len()))
            .collect(),
    };
    for (at, count) in heads {
        let hunk = &file.hunks[at];
        let head = format!(
            "@@ -{},{} +{},{} @@",
            hunk.old.0, hunk.old.1, hunk.new.0, hunk.new.1
        );
        put(b'@', false, head.as_bytes());
        for line in body.by_ref().take(count) {
            let mark = match line.kind {
                LineKind::Context => b' ',
                LineKind::Add => b'+',
                LineKind::Remove => b'-',
                LineKind::NoNewline => b'\\',
            };
            put(mark, line.clipped, line.text);
        }
    }
    out
}

#[cfg(test)]
mod tests;
