//! What the closed sandboxed terminals of the projects left running: asked of, ended and told of, by
//! one way for every event that has to know.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::activity::{self, Leaver};
use super::project_move::Terminals;
use super::terminal::Shell;
use super::turn::Turn;
use super::unended::Left;
use super::{AgentCaps, now_ms};
use crate::confined::{self, Programs};
use kernel_processes::exec::End;

impl AgentCaps {
    /// Ends what the closed sandboxed terminals of a project, or of every one for none, left running,
    /// while every agent can be looked at. A project that has one open is left as it is, since asking
    /// would end that too. Input: the turn, so that none opens meanwhile, and the project.
    ///
    /// # Errors
    ///
    /// Each project of which something still runs or cannot be told, none where the projects cannot
    /// be told.
    fn terminals_ended(&self, held: &mut Turn<'_>, project: Option<&str>) -> Result<(), Vec<Left>> {
        let state_root = self.layout.state_root();
        let asked = held
            .unended
            .unsettled(state_root, project)
            .map_err(|error| {
                eprintln!("terminals_unlisted {}", error.kind());
                Vec::new()
            })?;
        for project in &asked {
            let now = self.projects.launch_paths(project).ok();
            held.unended.asks(project, now);
        }
        let homes: Vec<_> = asked
            .iter()
            .map(|project| confined::of_terminals(state_root, project))
            .collect();
        let answers = match homes.is_empty() {
            true => Vec::new(),
            false => held.apart(|| confined::ended(&homes)),
        };
        assert_eq!(answers.len(), asked.len(), "an answer for each project");
        held.unended.told(project, asked.into_iter().zip(answers))
    }

    /// [`Self::terminals_ended`], and tells in each project's activity of the programs that could not
    /// be ended. Output: whether nothing is left.
    pub(super) fn terminals_ended_or_told(
        &self,
        held: &mut Turn<'_>,
        project: Option<&str>,
    ) -> bool {
        let ended = self.terminals_ended(held, project);
        for (project, programs) in ended.as_ref().err().into_iter().flatten() {
            let state_root = self.layout.state_root();
            activity::note_left(state_root, project, Leaver::Terminal, programs, now_ms());
        }
        ended.is_ok()
    }

    /// Ends what a project's editor left in its sandbox, which must no longer be one the project
    /// allows, while every agent can be looked at, and tells of it as
    /// [`Self::terminals_ended_or_told`] does. Output: whether nothing is left.
    #[cfg(unix)]
    pub(super) fn editor_ended_or_told(&self, held: &mut Turn<'_>, project: &str) -> bool {
        let state_root = self.layout.state_root();
        let Some(home) = confined::of_editor(state_root, project) else {
            return true;
        };
        let ended = held.apart(|| confined::ended(&[Some(home)])).remove(0);
        if let Err(programs) = &ended {
            activity::note_left(state_root, project, Leaver::Editor, programs, now_ms());
        }
        ended.is_ok()
    }

    /// Ends, once the access of a project was lowered, whatever its closed sandboxed terminals left
    /// running. The ones still open where something left has more than the project allows now are
    /// closed first, since it can only be ended together with them, unless it was asked of under the
    /// choices the project still has. The project's activity tells of that, and of what is not known to
    /// have ended.
    pub(super) fn end_lowered(&self, held: &mut Turn<'_>) {
        let state_root = self.layout.state_root();
        let choices = |project: &str| self.projects.launch_paths(project).ok();
        let asked = held.unended.asked_under(choices);
        let wider = held.unended.wider(state_root, |project, was| {
            let now = choices(project).zip(self.projects.root(project));
            now.zip(was)
                .is_none_or(|((paths, root), was)| was.wider_than(paths, &root))
        });
        for project in wider.difference(&asked) {
            if !held.unended.open(project) {
                continue;
            }
            let confined = |shell: &Shell| shell.project == *project && shell.was.confined();
            let shells = held.shells.iter().filter(|(_, shell)| confined(shell));
            let open: Vec<String> = shells.map(|(id, _)| id.clone()).collect();
            for id in &open {
                if let Err(refusal) = self.end_shell(held, id) {
                    eprintln!("agents_lowered_stop_failed id={id} {refusal:?}");
                }
            }
            activity::note_closed_terminals(state_root, project, now_ms());
        }
        let left = self.terminals_ended(held, None).err();
        let unasked = left.as_ref().is_some_and(Vec::is_empty);
        let left: BTreeMap<String, Programs> = left.into_iter().flatten().collect();
        for project in &wider {
            let untold = || (unasked || held.unended.open(project)).then(Programs::new);
            if let Some(programs) = left.get(project).cloned().or_else(untold) {
                let from = Leaver::Terminal;
                activity::note_keeps_access(state_root, project, from, &programs, now_ms());
            }
        }
    }

    /// What the terminals of a project, or of any for none, with those of its editor, leave as far as
    /// is known, with nothing asked. One whose shell ended by itself is not open. Input: the project.
    /// Output: none when no terminal is open and everything the sandboxed ones started is known to have
    /// ended.
    pub(crate) fn terminals_known(&self, project: Option<&str>) -> Option<Terminals> {
        self.known(&mut self.held(), project)
    }

    fn known(&self, held: &mut Turn<'_>, project: Option<&str>) -> Option<Terminals> {
        self.settle_shells(held);
        let of = |shell: &Shell| project.is_none_or(|named| shell.project == named);
        if held
            .shells
            .values()
            .any(|shell| of(shell) && self.runs.end(shell.run.0, shell.run.1) == Ok(End::Open))
            || held.unended.opens(project)
        {
            return Some(Terminals::Open);
        }
        held.unended
            .may_remain(project)
            .then_some(Terminals::Unended)
    }

    /// [`Self::terminals_known`], once what the closed ones left running was ended. Input: the
    /// project, none for every one.
    pub(crate) fn terminals_left(&self, project: Option<&str>) -> Option<Terminals> {
        let mut held = self.held();
        match self.known(&mut held, project)? {
            Terminals::Open => Some(Terminals::Open),
            Terminals::Unended => {
                let ended = self.terminals_ended_or_told(&mut held, project);
                (!ended).then_some(Terminals::Unended)
            }
        }
    }

    /// Ends what the terminals of an earlier host left running, on a thread of its own, and starts
    /// none when nothing is known to be left.
    pub(crate) fn end_left_at_start(self: &Arc<Self>) {
        if !self.held().unended.may_remain(None) {
            return;
        }
        let caps = Arc::clone(self);
        let asking = std::thread::Builder::new().name("terminals-left".to_owned());
        let spawned = asking.spawn(move || {
            caps.terminals_ended_or_told(&mut caps.held(), None);
        });
        if let Err(error) = spawned {
            eprintln!("terminals_left_unasked {error}");
        }
    }
}
