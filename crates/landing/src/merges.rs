use std::collections::HashSet;

use crate::{branch_name, object};

/// A listing of commits that is not well formed.
pub const UNREADABLE: &str = "landing_merges_unreadable";
/// More than [`COMMITS_MAX`] commits, so what their merges brought in cannot all be told.
pub const TOO_MANY: &str = "landing_merges_too_many";

/// The most commits of an agent's own that are looked through for merges.
pub const COMMITS_MAX: usize = 10_000;

/// What [`crate::Verb::OwnCommits`] has git print of a commit, after the line git names it on:
/// its parents and its subject, split by NUL.
pub(crate) const FORMAT: &str = "--format=%P%x00%s";

/// The name of the commit a worktree is on.
const HEAD: &str = "HEAD";

/// A merge that brought in commits from outside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outside {
    /// The parents after its first that none of the known commits holds.
    pub brought: Vec<String>,
    pub subject: String,
}

/// Where a walk over an agent's commits starts: a full object id, `HEAD` or a full
/// `refs/heads/` name. Input: the text. Output: the text, or the refusal code.
pub(crate) fn tip(text: &str) -> Result<&str, &'static str> {
    match text.strip_prefix("refs/heads/") {
        Some(branch) => branch_name(branch).map(|_| text),
        None if text == HEAD => Ok(text),
        None => object(text),
    }
}

/// Reads the output of [`crate::Verb::OwnCommits`]: the merges with a parent, after their
/// first, that is itself one of the listed commits, so none of the known commits holds it.
/// Input: the output. Output: those merges, newest first, [`TOO_MANY`] when none is found in a
/// listing over its bound, or [`UNREADABLE`].
pub fn outside(out: &[u8]) -> Result<Vec<Outside>, &'static str> {
    if out.is_empty() {
        return Ok(Vec::new());
    }
    let body = out.strip_suffix(b"\n").ok_or(UNREADABLE)?;
    let mut lines = body.split(|byte| *byte == b'\n');
    let mut listed = HashSet::new();
    let mut merges = Vec::new();
    while let Some(named) = lines.next() {
        let commit = named.strip_prefix(b"commit ").and_then(id);
        let commit = commit.ok_or(UNREADABLE)?;
        let line = lines.next().ok_or(UNREADABLE)?;
        let cut = line.iter().position(|byte| *byte == 0).ok_or(UNREADABLE)?;
        let (parents, subject) = (&line[..cut], &line[cut + 1..]);
        if !listed.insert(commit) {
            return Err(UNREADABLE);
        }
        if parents.is_empty() {
            continue;
        }
        let parents: Option<Vec<&str>> = parents.split(|byte| *byte == b' ').map(id).collect();
        let parents = parents.ok_or(UNREADABLE)?;
        if parents.len() > 1 {
            merges.push((parents, subject));
        }
    }
    let found: Vec<Outside> = merges
        .iter()
        .map(|(parents, subject)| Outside {
            brought: parents[1..]
                .iter()
                .filter(|parent| listed.contains(*parent))
                .map(|parent| (*parent).to_owned())
                .collect(),
            subject: String::from_utf8_lossy(subject).into_owned(),
        })
        .filter(|merge| !merge.brought.is_empty())
        .collect();
    if found.is_empty() && listed.len() > COMMITS_MAX {
        return Err(TOO_MANY);
    }
    Ok(found)
}

fn id(text: &[u8]) -> Option<&str> {
    object(std::str::from_utf8(text).ok()?).ok()
}

#[cfg(all(test, unix))]
mod tests;
