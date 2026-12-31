use landing::merges::{self, Outside};
use landing::{Lease, Verb};

use super::super::git::{FAILED, Git};
use super::super::own_branch::{self, On};
use super::super::records::Record;
use super::AgentCaps;
use crate::layout::remove_folder;

/// The refusal of work that merged another branch.
pub(super) const MERGED: &str = "agents_merged_other_work";
/// The refusal of work with more commits than are looked through.
const TOO_MANY: &str = "agents_merges_too_many";
/// The refusal of work whose commits cannot be read.
const UNREADABLE: &str = "agents_merges_unreadable";

/// The merges in an agent's work that brought in a commit held neither by the branch the work
/// goes to, nor by the branch the project is on, nor by the commits the agent's copy started
/// from and was updated to. A merge's first parent is not asked about. Inputs: the git,
/// the agent, the commit of the branch the work goes to, and the agent's own commit when that
/// lands as it is; without it the agent's branch is read where the agent keeps it. What else
/// the copy has checked out is read either way. Output: the merges, newest first, or
/// [`TOO_MANY`] or [`UNREADABLE`].
pub(super) fn outside(
    git: &Git<'_>,
    record: &Record,
    onto: &str,
    lands: Option<&str>,
) -> Result<Vec<Outside>, &'static str> {
    let started = record.started_from.as_ref().unwrap_or(&record.base);
    let mut known = vec![onto.to_owned()];
    for commit in [&record.base, started].into_iter().chain(&record.brought) {
        if !known.contains(commit) {
            known.push(commit.clone());
        }
    }
    let found = beyond(git, record, &known, lands)?;
    if found.is_empty() {
        return Ok(found);
    }
    match git.id(&Verb::Head) {
        Ok(head) if !known.contains(&head) => known.push(head),
        _ => return Ok(found),
    }
    beyond(git, record, &known, lands)
}

/// [`outside`] for the commits that are `known`.
fn beyond(
    git: &Git<'_>,
    record: &Record,
    known: &[String],
    lands: Option<&str>,
) -> Result<Vec<Outside>, &'static str> {
    let mut found = match lands {
        Some(head) => walked(git, None, vec![head.to_owned()], known)?,
        None => Vec::new(),
    };
    let copy = if record.own_branch {
        in_own_git(git, record, known, lands.is_none())?
    } else {
        in_project_git(git, record, known, lands.is_none())?
    };
    for merge in copy {
        if !found.contains(&merge) {
            found.push(merge);
        }
    }
    Ok(found)
}

/// Reads a copy that shares the project's git folder. Inputs: as [`beyond`], and whether the
/// agent's branch is read beside what else the copy has checked out. Output: the merges.
fn in_project_git(
    git: &Git<'_>,
    record: &Record,
    known: &[String],
    branch: bool,
) -> Result<Vec<Outside>, &'static str> {
    let lease = AgentCaps::lease(record);
    let mut tips = Vec::new();
    if own_branch::checked_out(&lease.gitdir) != Some(On::Branch(record.branch.clone())) {
        tips.push("HEAD".to_owned());
    }
    let tip = own_branch::tip(&record.root.join(".git"), &record.branch);
    if branch && tip.is_none_or(|tip| !known.contains(&tip)) {
        tips.push(format!("refs/heads/{}", record.branch));
    }
    walked(git, Some(lease), tips, known)
}

/// Reads a copy with a git folder of its own, whose files alone are read there, through a
/// repository of the host's that borrows its objects. Inputs and output: as
/// [`in_project_git`].
fn in_own_git(
    git: &Git<'_>,
    record: &Record,
    known: &[String],
    branch: bool,
) -> Result<Vec<Outside>, &'static str> {
    let copy = AgentCaps::worktree(record);
    let own = copy.join(".git");
    let tip = own_branch::head(&copy, &record.branch).map_err(|_| UNREADABLE)?;
    let on = match own_branch::checked_out(&own).ok_or(UNREADABLE)? {
        On::Branch(name) => own_branch::tip(&own, &name).ok_or(UNREADABLE)?,
        On::Commit(commit) => commit,
    };
    let mut tips = Vec::new();
    if on != tip {
        tips.push(on);
    }
    if branch {
        tips.push(tip);
    }
    tips.retain(|tip| !known.contains(tip));
    let Some(first) = tips.first() else {
        return Ok(Vec::new());
    };
    let first = first.clone();
    beside_own(record, &first, |lease| {
        walked(git, Some(lease), tips, known)
    })
}

/// Has `run` read the commits of a copy with a git folder of its own through a repository of the
/// host's that borrows its objects, and removes that. Inputs: the agent, one of its commits and
/// what runs. Output: what that gave, or `agents_own_branch_failed`.
pub(super) fn beside_own<T>(
    record: &Record,
    commit: &str,
    run: impl FnOnce(Lease) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let copy = AgentCaps::worktree(record);
    let folder = AgentCaps::lease(record).gitdir.join("merges.git");
    let lease = Lease {
        gitdir: folder.clone(),
        path: copy.clone(),
    };
    let done = own_branch::staging(&folder, &record.root, &copy, &record.branch, commit)
        .and_then(|()| own_branch::cut_short(&folder, &record.root))
        .and_then(|()| run(lease));
    let _ = remove_folder(&folder);
    done
}

/// Walks the commits the tips hold and no known one does. Inputs: the git, the repository when
/// it is not the project's, the tips and the known commits. Output: the merges that brought in
/// one of them, none for no tip.
fn walked(
    git: &Git<'_>,
    lease: Option<Lease>,
    mut tips: Vec<String>,
    known: &[String],
) -> Result<Vec<Outside>, &'static str> {
    tips.retain(|tip| !known.contains(tip));
    if tips.is_empty() {
        return Ok(Vec::new());
    }
    let listed = git.output(&Verb::OwnCommits {
        lease,
        tips,
        known: known.to_vec(),
    });
    let listed = listed.map_err(|code| if code == FAILED { UNREADABLE } else { code })?;
    merges::outside(&listed).map_err(|code| match code {
        merges::TOO_MANY => TOO_MANY,
        _ => UNREADABLE,
    })
}

#[cfg(test)]
mod tests;
