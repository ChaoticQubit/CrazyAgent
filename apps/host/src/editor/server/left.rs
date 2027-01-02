//! What a stop of an editor could not end, asked again at each later try.

use std::collections::BTreeMap;
use std::path::PathBuf;

use kernel_processes::exec::Containment;
use rustix::process::Pid;

use super::Policy;
use crate::confined::{self, Programs};

/// What tells whether anything an editor started still runs.
pub(super) enum Ask {
    /// The folder only its sandbox may write into.
    Sandbox(PathBuf),
    /// What follows a Full access editor, none where nothing does.
    Followed(Option<Box<dyn Containment>>),
}

/// What a stop could not end.
pub(super) struct Left {
    /// Processes known by their own id.
    pub(super) processes: Vec<Pid>,
    /// The server's group, when it still had a member.
    pub(super) group: Option<Pid>,
    /// What to ask, none once it told that nothing is left.
    pub(super) ask: Option<Ask>,
    /// The policy and folder it ran under, none when that was not kept.
    pub(super) under: Option<(Policy, PathBuf)>,
}

impl Left {
    /// What an earlier host may have left in the sandbox of a project's editor. Input: the editor's
    /// data folder.
    pub(super) fn by_an_earlier_host(data: PathBuf) -> Self {
        Self {
            processes: Vec::new(),
            group: None,
            ask: Some(Ask::Sandbox(data)),
            under: None,
        }
    }

    /// Asks whether any of it still runs, and ends what it may end, for one that is not asked of by
    /// its sandbox.
    ///
    /// # Errors
    ///
    /// The name and number of each program that still runs, or none when it cannot be told which or
    /// whether one does.
    fn asked(&mut self) -> Result<(), Programs> {
        match self.ask.take() {
            Some(Ask::Followed(Some(ends))) => ends.end_or_keep().map_err(|(_, kept)| {
                let named = kept.as_ref().map(|kept| kept.named());
                self.ask = Some(Ask::Followed(kept));
                named.unwrap_or_default()
            }),
            Some(ask) => {
                self.ask = Some(ask);
                Err(Programs::new())
            }
            None => {
                let there = self.processes.iter().any(|pid| there(*pid))
                    || self.group.is_some_and(group_there);
                (!there).then_some(()).ok_or_else(Programs::new)
            }
        }
    }
}

/// Asks of everything some projects' editors left at once, and ends what it may end. Input: each with
/// its project, none of whose editors may run. Output: what of it is not known to have ended, and by
/// project the name and number of each program that still runs, none when it cannot be told which or
/// whether one does.
pub(super) fn asked(
    left: Vec<(String, Left)>,
) -> (Vec<(String, Left)>, BTreeMap<String, Programs>) {
    let (boxed, others): (Vec<_>, Vec<_>) = left
        .into_iter()
        .partition(|(_, left)| matches!(left.ask, Some(Ask::Sandbox(_))));
    let homes: Vec<_> = boxed
        .iter()
        .map(|(_, left)| match &left.ask {
            Some(Ask::Sandbox(home)) => Some(home.clone()),
            _ => None,
        })
        .collect();
    let answers = std::thread::scope(|scope| {
        let asking: Vec<_> = others
            .into_iter()
            .map(|(project, mut left)| {
                scope.spawn(move || {
                    let answer = left.asked();
                    (project, left, answer)
                })
            })
            .collect();
        let boxed = boxed.into_iter().zip(confined::ended(&homes));
        let mut answers: Vec<_> = boxed
            .map(|((project, left), answer)| (project, left, answer))
            .collect();
        answers.extend(
            asking
                .into_iter()
                .map(|one| one.join().expect("an ask does not panic")),
        );
        answers
    });
    let mut still = Vec::new();
    let mut named = BTreeMap::<String, Programs>::new();
    for (project, left, answer) in answers {
        if let Err(programs) = answer {
            named.entry(project.clone()).or_default().extend(programs);
            still.push((project, left));
        }
    }
    for programs in named.values_mut() {
        programs.sort();
        programs.dedup();
    }
    (still, named)
}

pub(super) fn there(process: Pid) -> bool {
    rustix::process::test_kill_process(process).is_ok()
}

pub(super) fn group_there(group: Pid) -> bool {
    rustix::process::test_kill_process_group(group).is_ok()
}
