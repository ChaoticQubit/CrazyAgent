use landing::{Lease, Verb};

use super::super::git::Git;
use super::super::own_branch::{self, On};
use super::super::records::Record;
use super::AgentCaps;
use super::outside_merges::beside_own;
use super::update::tip_of;

/// The commits the host itself put an agent's copy on: its base, the one it started from and the
/// ones earlier updates brought in. Input: the agent. Output: them, the base first.
fn known(record: &Record) -> Vec<String> {
    let mut known = vec![record.base.clone()];
    for commit in record.started_from.iter().chain(&record.brought) {
        if !known.contains(commit) {
            known.push(commit.clone());
        }
    }
    known
}

/// The newest commits a target shares with others. Inputs: the git, the repository when it is not
/// the project's, the target and the others. Output: them in a fixed order, none when it shares
/// none.
fn newest(
    git: &Git<'_>,
    lease: Option<Lease>,
    target: &str,
    others: Vec<String>,
) -> Result<Vec<String>, &'static str> {
    let ran = git.run(&Verb::MergeBase {
        lease,
        commit: target.to_owned(),
        others,
    })?;
    if !landing::check::held(ran.code)? {
        return Ok(Vec::new());
    }
    let mut found = landing::object_ids(&ran.out)?;
    found.sort_unstable();
    Ok(found)
}

/// The commits work of the agent is merged with a target over. That is the agent's base while the
/// agent took in nothing of the target itself, whatever the target was set to meanwhile. Else it
/// is the newest commits both histories hold, so that what the agent did with the target's
/// changes stays, and beside them the base where the target no longer holds that and the agent
/// took in a part of the target alone. Inputs: the git, the agent, the target and the commits the
/// work is made on. Output: at least one commit.
fn over(
    git: &Git<'_>,
    record: &Record,
    target: &str,
    made_on: &[String],
) -> Result<Vec<String>, &'static str> {
    let base = vec![record.base.clone()];
    let known = known(record);
    let mut all = known.clone();
    all.extend(made_on.iter().filter(|on| !known.contains(on)).cloned());
    let Some(first) = all.get(known.len()).cloned() else {
        return Ok(base);
    };
    let own = match record.own_branch {
        true => beside_own(record, &first, |lease| {
            newest(git, Some(lease), target, all)
        })?,
        false => newest(git, None, target, all)?,
    };
    if own == base {
        return Ok(base);
    }
    let brought = newest(git, None, target, known)?;
    if own == brought {
        return Ok(base);
    }
    let settled = own == [target] || brought.contains(&record.base);
    Ok(if settled { own } else { [base, own].concat() })
}

/// [`over`] for the commits of the agent's branch up to `tip`.
pub(super) fn for_branch(
    git: &Git<'_>,
    record: &Record,
    target: &str,
    tip: &str,
) -> Result<Vec<String>, &'static str> {
    over(git, record, target, &[tip.to_owned()])
}

/// What the files of a copy are merged over.
pub(super) struct Files {
    pub(super) over: Vec<String>,
    /// The commit the files are made on, none while more than its history counts.
    pub(super) on: Option<String>,
}

/// [`over`] for the files of the agent's copy, which are made on what the copy has checked out. A
/// merge that is not committed yet counts as taken in but settles nothing, so the base stays
/// beside it, as it does where the copy does not say plainly what it has checked out.
pub(super) fn for_files(
    git: &Git<'_>,
    record: &Record,
    target: &str,
) -> Result<Files, &'static str> {
    let lease = AgentCaps::lease(record);
    let (folder, refs) = match record.own_branch {
        true => (lease.path.join(".git"), lease.path.join(".git")),
        false => (lease.gitdir, record.root.join(".git")),
    };
    let plain = match own_branch::checked_out(&folder) {
        Some(On::Branch(name)) => own_branch::tip(&refs, &name),
        Some(On::Commit(commit)) => Some(commit),
        None => None,
    };
    let mut made_on = own_branch::merging(&folder);
    let on = plain.clone().filter(|_| made_on.is_empty());
    made_on.push(match plain {
        Some(head) => head,
        None if record.own_branch => own_branch::head(&lease.path, &record.branch)?,
        None => tip_of(git, record)?,
    });
    let mut over = over(git, record, target, &made_on)?;
    if on.is_none() && !over.contains(&record.base) {
        over.push(record.base.clone());
    }
    Ok(Files { over, on })
}

/// [`for_files`] for an accept, always with the base, which is what the owner's diff shows the
/// work against. So nothing lands that the diff left out.
pub(super) fn for_accept(
    git: &Git<'_>,
    record: &Record,
    target: &str,
) -> Result<Vec<String>, &'static str> {
    let mut over = for_files(git, record, target)?.over;
    if !over.contains(&record.base) {
        over.push(record.base.clone());
    }
    Ok(over)
}

/// Merges two commits over each of some others. Inputs: the git, the commits merged over, the two
/// and the code of a conflict. Output: the merged tree, or that code where one of the merges has
/// a conflict or two of them differ.
pub(super) fn merged(
    git: &Git<'_>,
    over: &[String],
    ours: &str,
    theirs: &str,
    conflict: &'static str,
) -> Result<String, &'static str> {
    let mut trees = over
        .iter()
        .map(|base| AgentCaps::merge(git, base, ours, theirs, conflict));
    let tree = trees.next().ok_or(conflict)??;
    for other in trees {
        if other? != tree {
            return Err(conflict);
        }
    }
    Ok(tree)
}
