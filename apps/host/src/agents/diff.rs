use landing::diff::{self, FileDiff, FileStatus, LineKind, Page, Patch, Status};
use sdk::generated::agents::{Diff, DiffFile, DiffStatus};
use sdk::{LIST_ITEMS_MAX, Refusal};

use super::git::Git;
use super::{AgentCaps, Held, failed, rejected};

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
    match (diff::patch(&out, false)?.overflow, read) {
        (false, Read::Whole) | (true, Read::Names) => Ok(()),
        (true, Read::Whole) => Err("agents_changes_too_large"),
        (false, Read::Names) => Err("agents_changes_shown_whole"),
    }
}

impl AgentCaps {
    /// One page of an agent's diff since its base, uncommitted files included. `tree` names
    /// what was read while the changes can still be accepted, and is empty after that. A
    /// diff too large to show is `cut`: it names every file and holds no lines.
    /// Inputs: what is held, the agent's id and the page. Output: the page.
    pub(super) fn diffed(&self, held: &Held, id: &str, after: u32) -> Result<Diff, Refusal> {
        let record = Self::record(held, id)?;
        let git = self.git(&record.root);
        let (from, to, tree) = match (&record.accepted, &record.kept) {
            (Some((old, new)), _) => (old.clone(), new.clone(), String::new()),
            (None, Some(kept)) => (record.base.clone(), kept.clone(), String::new()),
            (None, None) => {
                let (commit, tree) = Self::agent_snapshot(&git, &record).map_err(failed)?;
                (record.base.clone(), commit, tree)
            }
        };
        let out = git.patch(&from, &to).map_err(failed)?;
        let patch = diff::patch(&out, false).map_err(failed)?;
        if patch.overflow {
            names(&git, &from, &to, tree, after)
        } else {
            page(&patch, tree, after)
        }
    }
}

/// One page of the names of every file that differs, for a diff too large to show. A rename
/// reads as a removal and an addition. Inputs: the git, the two commits, the tree and the
/// page. Output: the page.
fn names(git: &Git<'_>, from: &str, to: &str, tree: String, after: u32) -> Result<Diff, Refusal> {
    let listed = git.changed(from, to, false).map_err(failed)?;
    let all = diff::raw(&listed).map_err(failed)?;
    let total = all.len();
    let start = usize::try_from(after)
        .ok()
        .and_then(|page| page.checked_mul(LIST_ITEMS_MAX))
        .filter(|start| *start < total || *start == 0)
        .ok_or_else(|| rejected("agents_after_invalid"))?;
    let files = all
        .into_iter()
        .skip(start)
        .take(LIST_ITEMS_MAX)
        .map(|change| {
            let path = String::from_utf8_lossy(change.path).into_owned();
            let status = match change.status {
                Status::Added => DiffStatus::Added,
                Status::Deleted => DiffStatus::Deleted,
                _ => DiffStatus::Modified,
            };
            (path, status, change.old_mode, change.new_mode)
        })
        .map(|(path, status, old_mode, new_mode)| DiffFile {
            old_path: (status == DiffStatus::Deleted).then(|| path.clone()),
            new_path: (status != DiffStatus::Deleted).then_some(path),
            status,
            old_mode: (old_mode != 0).then_some(old_mode),
            new_mode: (new_mode != 0).then_some(new_mode),
            similarity: None,
            binary: false,
            hunks: 0,
        })
        .collect();
    Ok(Diff {
        files,
        total: u32::try_from(total).map_err(|_| failed("agents_git_failed"))?,
        cut: true,
        tree,
        pages: u32::try_from(total.div_ceil(LIST_ITEMS_MAX))
            .map_err(|_| failed("agents_git_failed"))?,
        continued: false,
        lines: Vec::new(),
    })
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
