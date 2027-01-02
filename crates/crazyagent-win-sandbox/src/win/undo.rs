use super::turn::Files;
use super::walk::Stopped;
use super::{BoundaryError, Words, left};
use crate::back::{Root, walks};
use crate::limit::{Limit, Reached};
use crate::plan::same;
use crate::say::say;

/// How many files and folders still let an agent in, the first of them, whether all of it is on drives
/// that are not there, and where a walk ended that came to its limit.
#[derive(Default)]
pub(super) struct Tally {
    count: usize,
    first: Option<String>,
    here: bool,
    endless: Option<Reached>,
}

impl Tally {
    /// Counts some more. Inputs: how many, the first of them and whether its drive is not there.
    pub(super) fn add(&mut self, count: usize, first: &str, away: bool) {
        assert!(count > 0);
        self.count += count;
        self.here |= !away;
        self.first.get_or_insert_with(|| first.to_owned());
    }

    /// Counts one more file or folder that is there, unless it is the first of them already. Input: its path.
    pub(super) fn add_once(&mut self, path: &str) {
        if !self.first.as_deref().is_some_and(|first| same(first, path)) {
            self.add(1, path, false);
        }
    }

    /// Counts a folder below which not all follows it yet. Inputs: its path and what ended the walk.
    pub(super) fn add_behind(&mut self, path: &str, why: BoundaryError) {
        self.add(1, path, false);
        if let BoundaryError::Endless(reached) = why {
            self.endless = Some(reached);
        }
    }

    /// Output: Ok when nothing is left, else what is.
    pub(super) fn answer(&self) -> Result<(), BoundaryError> {
        let Some(first) = self.first.clone() else {
            return Ok(());
        };
        Err(BoundaryError::Stays {
            count: self.count,
            first,
            away: !self.here,
            endless: self.endless.clone(),
        })
    }

    /// What keeps an agent from starting. Output: Ok when nothing is left, else the refusal.
    pub(super) fn refusal(self) -> Result<(), BoundaryError> {
        let Some(first) = self.first else {
            return Ok(());
        };
        if let Some(reached) = self.endless {
            return Err(BoundaryError::Endless(reached));
        }
        Err(BoundaryError::Kept {
            count: self.count,
            first,
        })
    }
}

/// Takes the container off the roots of one walk and all that lies below them ([`left::clear`]),
/// going on past what fails and naming it in the helper's log. Inputs: the container SID, the roots,
/// the places of single files, what this pass may still do and the tally of what is left. Output: the
/// roots that are done.
pub(super) fn cleared<'a>(
    container: &Words,
    roots: &[Root<'a>],
    files: &Files,
    limit: &mut Limit,
    tally: &mut Tally,
) -> Vec<&'a str> {
    let mut done = Vec::new();
    let cleared = left::clear(roots, container, files, limit);
    if cleared.shared > 0 {
        say(format_args!(
            "crazyagent-win-boundary: {} files and folders in {} let every packaged program in; \
             that stays, since their owner may have wanted it",
            cleared.shared, roots[0].path
        ));
    }
    for (root, left) in roots.iter().zip(cleared.left) {
        let Some((path, why)) = left.first else {
            done.push(root.path);
            continue;
        };
        say(format_args!(
            "crazyagent-win-boundary: {} files and folders in {} still let this agent in, the \
             first is {path} ({why})",
            left.count, root.path
        ));
        tally.add(left.count, &path, matches!(why, Stopped::Away));
        if matches!(why, Stopped::Endless) {
            tally.endless = Some(limit.reached());
        }
    }
    assert!(done.len() <= roots.len());
    done
}

/// What one withdrawal leaves to do: the roots still to be gone through, the paths that failed, whose
/// lists stay as their snapshots know them, the ones on a drive that is not there, the paths whose
/// guards ended, below which all has to follow, and the tally of what failed.
#[derive(Default)]
pub(super) struct Back<'a> {
    pub(super) roots: Vec<Root<'a>>,
    pub(super) failed: Vec<&'a str>,
    pub(super) away: Vec<&'a str>,
    pub(super) ended: Vec<&'a str>,
    pub(super) left: Tally,
}

impl<'a> Back<'a> {
    /// The walks that go through the roots, none around a path that failed.
    pub(super) fn walks(&self) -> Vec<Vec<Root<'a>>> {
        walks(&self.roots, &self.failed)
    }

    /// The roots of those walks.
    pub(super) fn walked(&self) -> Vec<Root<'a>> {
        self.walks().into_iter().flatten().collect()
    }

    /// Every path that is not done yet, but for what lies below the ended guards.
    pub(super) fn undone(&self) -> Vec<&'a str> {
        let roots = self.roots.iter().map(|root| root.path);
        roots
            .chain(self.failed.iter().copied())
            .chain(self.away.iter().copied())
            .collect()
    }
}
