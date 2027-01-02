//! What has to end before a project's folder changes its place or CrazyAgent forgets the project:
//! its editor and everything its terminals started. A sandbox names folders by their path, so a
//! program left running would reach whatever is at the old path next.

use super::Dispatch;
use crate::agents::activity::{self, Leaver};
use crate::agents::project_move::Terminals;

const TERMINALS: &str = "projects_terminals_unended";
const EDITOR: &str = "projects_editor_unended";

fn refusing(left: Option<Terminals>, open: &'static str) -> Result<(), &'static str> {
    match left {
        None => Ok(()),
        Some(Terminals::Open) => Err(open),
        Some(Terminals::Unended) => Err(TERMINALS),
    }
}

impl Dispatch {
    /// Refuses while the terminals of a project, or of every one for none, hold its folder where it
    /// is, once what the closed ones left running was ended. The store must not be held, since that
    /// takes a while. Inputs: the project and the code for an open terminal.
    ///
    /// # Errors
    ///
    /// That code, or `projects_terminals_unended`.
    pub(super) fn terminals_closed(
        &self,
        project: Option<&str>,
        open: &'static str,
    ) -> Result<(), &'static str> {
        let agents = self.agents.as_ref();
        refusing(
            agents.and_then(|agents| agents.terminals_left(project)),
            open,
        )
    }

    /// [`Self::terminals_closed`] by what is known, with nothing asked, for a call that holds the
    /// store.
    pub(super) fn terminals_known_closed(
        &self,
        project: Option<&str>,
        open: &'static str,
    ) -> Result<(), &'static str> {
        let agents = self.agents.as_ref();
        refusing(
            agents.and_then(|agents| agents.terminals_known(project)),
            open,
        )
    }

    /// Stops the editor of a project, or every one for none, and tells in a project's activity of
    /// each program its editor may have left running. The store must not be held, since a request of
    /// an editor that ends may wait for it.
    ///
    /// # Errors
    ///
    /// `projects_editor_unended` when something it started may still run.
    pub(super) fn editor_left(&self, project: Option<&str>) -> Result<(), &'static str> {
        self.editor.leave(project).map_err(|left| {
            for (project, programs) in &left {
                activity::note_left(
                    &self.state_root,
                    project,
                    Leaver::Editor,
                    programs,
                    super::now_ms(),
                );
            }
            EDITOR
        })
    }

    /// Ends the terminals and the editor of a project that goes, as [`Self::editor_left`] does.
    ///
    /// # Errors
    ///
    /// `projects_terminals_unended` or `projects_editor_unended` when something they started may
    /// still run.
    pub(super) fn project_left(&self, project: &str) -> Result<(), &'static str> {
        let agents = self.agents.as_ref();
        let whole = agents.is_none_or(|agents| agents.end_terminals(project));
        self.editor_left(Some(project))?;
        self.terminals_closed(Some(project), TERMINALS)?;
        whole.then_some(()).ok_or(TERMINALS)
    }

    /// [`Self::project_left`] for the project of a removal the owner confirmed. Input: the call's
    /// input; one that names no project ends nothing.
    pub(super) fn removed_left(&self, input: &[u8]) -> Result<(), &'static str> {
        let asked = serde_json::from_slice::<serde_json::Value>(input).ok();
        match asked.as_ref().and_then(|asked| asked["project"].as_str()) {
            Some(project) => self.project_left(project),
            None => Ok(()),
        }
    }
}
