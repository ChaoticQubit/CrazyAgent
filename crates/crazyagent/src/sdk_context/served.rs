use super::settings::{edits, mode, order, repeated};
use super::{CALLER_REFUSED, CONTEXT_PLUGIN, REQUEST_REFUSED, TextsProvider};
use crate::engine::owner::transport::process::{save_settings_at, stored_settings, team_member};
use crate::instruction_files::Settings;
use crate::protocol::ProjectId;
use crazyagent_plugin_context::{BUDGET, BUDGET_FIXED, CHUNKS_MAX, chunks};
use rusqlite::Transaction;
use sdk::Refusal;
use sdk::generated::context_rows::{self, Order, StoredOrder, Texts};

/// The `context_rows` provider behind the served `context` stem, in the call site's
/// transaction: it answers only the context plugin, only a set-up project, and for texts
/// only an agent of that project, reading the texts in the order a 2.4.4 launch reads them.
/// No plugin holds `context.read` or `context.settings_write` yet, so nothing builds it
/// outside the rows.
#[cfg_attr(
    not(all(test, unix)),
    expect(dead_code, reason = "no bundled plugin calls the context stem yet")
)]
pub(crate) struct ServedRows<'t, 'c> {
    tx: &'t Transaction<'c>,
}

#[cfg_attr(
    not(all(test, unix)),
    expect(dead_code, reason = "no bundled plugin calls the context stem yet")
)]
impl<'t, 'c> ServedRows<'t, 'c> {
    /// A provider reading and writing in one transaction, immediate for a save. Input: the
    /// transaction. Output: it.
    pub(crate) fn new(tx: &'t Transaction<'c>) -> Self {
        Self { tx }
    }

    /// Refuses another caller, then a project id that does not parse or names no set-up
    /// project. Inputs: the caller and the project id. Output: the project, or the refusal.
    fn admit(&self, caller: &str, project: &str) -> Result<ProjectId, Refusal> {
        if caller != CONTEXT_PLUGIN {
            return Err(rejected(CALLER_REFUSED));
        }
        let project = ProjectId::new(project).map_err(|_| rejected(REQUEST_REFUSED))?;
        let known: bool = self
            .tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM project_setups WHERE project=?1)",
                [project.as_str()],
                |row| row.get(0),
            )
            .map_err(|_| failed("instruction_settings_unavailable"))?;
        match known {
            true => Ok(project),
            false => Err(rejected(REQUEST_REFUSED)),
        }
    }

    /// Refuses an agent id out of the store's range or of another project. Inputs: the
    /// project and the agent id. Output: the id as the store keeps it, or the refusal.
    fn member(&self, project: &ProjectId, agent: u64) -> Result<i64, Refusal> {
        let agent = match i64::try_from(agent) {
            Ok(agent) if agent > 0 => agent,
            _ => return Err(rejected(REQUEST_REFUSED)),
        };
        match team_member(self.tx, project, agent) {
            Ok(true) => Ok(agent),
            Ok(false) => Err(rejected(REQUEST_REFUSED)),
            Err(error) => Err(failed(&error.0)),
        }
    }
}

impl context_rows::Provide for ServedRows<'_, '_> {
    /// Serves one agent's texts to the context plugin: the project's launch settings, the
    /// owner's text for the agent, then the app and project texts the mode gives, each in
    /// chunks. Inputs: the caller, the project id and the agent id. Output: the texts,
    /// `context_rows_caller`, `context_rows_request` for an unknown project, no agent or an
    /// agent of another project, or a read code as a failure.
    fn texts(
        &self,
        caller: &'static str,
        project: String,
        agent: Option<u64>,
    ) -> Result<Texts, Refusal> {
        let project = self.admit(caller, &project)?;
        let agent = self.member(&project, agent.ok_or_else(|| rejected(REQUEST_REFUSED))?)?;
        let launch = crate::launch_context::agent_project(self.tx, &project)
            .map_err(|error| failed(&error.0))?;
        let (own, _) = crate::storage::agent_text::read(self.tx, &project, agent)
            .map_err(|error| failed(&error.0))?;
        assert!(own.len() <= crate::agent_home::TEXT_BYTES_MAX);
        let mut texts = TextsProvider::new(&launch)
            .read()
            .map_err(|error| failed(&error.0))?;
        assert!(texts.agent.is_empty());
        texts.agent = chunks(&own);
        assert!(texts.agent.len() <= CHUNKS_MAX);
        Ok(texts)
    }

    /// Serves a set-up project's stored settings to the context plugin. Inputs: the caller
    /// and the project id. Output: the order with its version, a refusal for another caller
    /// or project, or the read code as a failure.
    fn settings(&self, caller: &'static str, project: String) -> Result<StoredOrder, Refusal> {
        let project = self.admit(caller, &project)?;
        let (stored, version) =
            stored_settings(self.tx, &project).map_err(|error| failed(&error.0))?;
        Ok(StoredOrder {
            order: order(stored),
            version,
        })
    }

    /// Saves the context plugin's order over a set-up project's stored settings, keeping
    /// their transcripts and Edit with AI choices, when the version is still current. The
    /// save is recorded as the owner's, since no plugin holds `context.settings_write`; a
    /// plugin writer must exist before any plugin is granted it. Inputs: the caller, the project id, the order and the version read. Output: nothing,
    /// a refusal for another caller, project or budget, or the save code, `stale_revision`
    /// for an older version, as a failure.
    fn save_settings(
        &self,
        caller: &'static str,
        project: String,
        order: Order,
        version: Option<u64>,
    ) -> Result<(), Refusal> {
        let project = self.admit(caller, &project)?;
        if order.budget != BUDGET {
            return Err(rejected(BUDGET_FIXED));
        }
        let (stored, _) = stored_settings(self.tx, &project).map_err(|error| failed(&error.0))?;
        let settings = Settings {
            mode: mode(order.mode),
            edits: edits(order.edits),
            repeated: repeated(order.repeated),
            ..stored
        };
        save_settings_at(self.tx, &project, settings, version)
            .map(|_| ())
            .map_err(|error| failed(&error.0))
    }
}

/// A rejection with a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// A failure with a code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}
