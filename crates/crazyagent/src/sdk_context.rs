use std::cell::{Cell, RefCell};

use crate::agent_home::{AgentHomeError, AgentProject, GIVEN_BYTES_MAX, Given, Repeated};
use crate::instruction_files::Mode;
use crate::sdk_slice::{CallRecord, EngineRefusals};
use bus_gateway::{Gateway, Grants, Switches};
use crazyagent_plugin_context::{CHUNKS_MAX, TOO_LARGE_APP, TOO_LARGE_PROJECT, chunks};
use sdk::Refusal;
use sdk::generated::context_rows::{self, Order, StoredOrder, Texts};
use sdk_host::{Bound, Providers};

/// The bundled plugin that builds the launch instructions, the one caller
/// `context_rows.texts` answers.
pub(crate) const CONTEXT_PLUGIN: &str = "context";

/// The refusal a `context_rows.texts` call from any plugin but the context plugin gets.
const CALLER_REFUSED: &str = "context_rows_caller";

/// The refusal a `context_rows.texts` call gets for any project but the one the engine asked
/// the plugin for.
const REQUEST_REFUSED: &str = "context_rows_request";

const _: () = assert!(crazyagent_plugin_context::GIVEN_BYTES_MAX == GIVEN_BYTES_MAX);
const _: () = assert!(GIVEN_BYTES_MAX <= crate::agent_home::PROCESS_BYTES_MAX);
const _: () =
    assert!(crazyagent_plugin_context::TEXT_BYTES_MAX == crate::agent_home::TEXT_BYTES_MAX);

/// A bundled context plugin's launch entry: what the plugin crate exports for the engine to
/// call with the host bound to it. Inputs: the host and the project id. Output: the launch
/// text, which the engine reads as input, never as an invariant.
pub(crate) type GivenEntry = fn(&dyn sdk::Host, String) -> Result<String, Refusal>;

/// Builds what every agent of a project receives at a launch through the bundled context
/// plugin, the generated SDK and the bus gateway's switch and grant checks, on the calling
/// thread. Input: the project. Output: the same text or code `agent_home::text` gave in
/// 2.4.4, or `plugin_call_refused` / `plugin_call_invalid`.
pub(crate) fn given(project: &AgentProject) -> Result<Given, AgentHomeError> {
    let provider = TextsProvider::new(project);
    given_with(
        crazyagent_plugin_context::given,
        crate::sdk_slice::bundled_grants(),
        crate::app_plugins::switches(),
        crate::sdk_slice::engine_refusals(),
        &provider,
    )
}

/// Builds the launch text through a plugin entry with a given grant table, plugin switches,
/// refusal sink and provider. The plugin's answer is input: a refusal the gateway recorded in
/// this call is `plugin_call_refused`; one served call whose text fits is that text; a failed
/// call whose code is the kept read error is that error; a size refusal is the engine's own
/// size code for that part; every other shape is `plugin_call_invalid`. Inputs: the entry,
/// the grants, the switches, the sink and the provider. Output: the launch text or its error.
pub(crate) fn given_with(
    entry: GivenEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    provider: &TextsProvider<'_>,
) -> Result<Given, AgentHomeError> {
    let record = CallRecord {
        sink: refusals,
        refused: Cell::new(false),
    };
    let gateway = Gateway::new(grants, &record, switches);
    let providers = Providers {
        context_rows: provider,
        editor: &crate::security_caps::Absent,
        events: &crate::security_caps::Absent,
        fs: &crate::security_caps::Absent,
        message_rows: &crate::security_caps::Absent,
        model_rows: &crate::security_caps::Absent,
        net: &crate::security_caps::Absent,
        process: &crate::security_caps::Absent,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        storage: &crate::security_caps::Absent,
        update: &crate::security_caps::Absent,
        workflow_graphs: &crate::security_caps::Absent,
    };
    let host = Bound::new(gateway.bind(CONTEXT_PLUGIN), &providers);
    let result = entry(&host, provider.project.id.as_str().to_owned());
    if record.refused.get() {
        return Err(AgentHomeError("plugin_call_refused".to_owned()));
    }
    let invalid = || Err(AgentHomeError("plugin_call_invalid".to_owned()));
    let (calls, app_reads, project_reads) = provider.counts();
    if calls != 1 {
        return invalid();
    }
    assert!(app_reads <= 1 && project_reads <= 1);
    match (result, provider.error.take()) {
        (Ok(text), None) if text.len() <= GIVEN_BYTES_MAX => Ok(Given {
            text,
            files: Vec::new(),
            section_bytes: 0,
        }),
        (Err(Refusal::Failed { code }), Some(error)) if code == error.0 => Err(error),
        (Err(Refusal::Rejected { code }), None) if code == TOO_LARGE_APP => {
            Err(crate::agent_home::too_large("app"))
        }
        (Err(Refusal::Rejected { code }), None) if code == TOO_LARGE_PROJECT => {
            Err(crate::agent_home::too_large("project"))
        }
        _ => invalid(),
    }
}

/// The `context_rows.texts` provider for one launch text: it answers only the context plugin
/// and only the project the engine asked for, reads the app and project texts the project's
/// stored mode gives, counts every call and read it serves, and keeps the read error for the
/// caller.
pub(crate) struct TextsProvider<'p> {
    project: &'p AgentProject,
    calls: Cell<u32>,
    app_reads: Cell<u32>,
    project_reads: Cell<u32>,
    error: RefCell<Option<AgentHomeError>>,
}

impl<'p> TextsProvider<'p> {
    /// A provider that has served no call. Input: the caller's project, with the mode and
    /// repeated choice it already read. Output: it.
    pub(crate) fn new(project: &'p AgentProject) -> Self {
        Self {
            project,
            calls: Cell::new(0),
            app_reads: Cell::new(0),
            project_reads: Cell::new(0),
            error: RefCell::new(None),
        }
    }

    /// The calls served, app reads and project reads so far. Output: the three counts.
    pub(crate) fn counts(&self) -> (u32, u32, u32) {
        (
            self.calls.get(),
            self.app_reads.get(),
            self.project_reads.get(),
        )
    }

    /// Reads the texts the project's mode gives and splits each into chunks the SDK carries.
    /// Output: the texts, or the engine's read error.
    fn read(&self) -> Result<Texts, AgentHomeError> {
        let project = self.project;
        let app = match project.mode.app() {
            true => {
                self.app_reads.set(self.app_reads.get().saturating_add(1));
                crate::agent_home::read_app(&project.data)?
            }
            false => String::new(),
        };
        let own = match (&project.folder, project.mode.project()) {
            (Some(folder), true) => {
                self.project_reads
                    .set(self.project_reads.get().saturating_add(1));
                crate::agent_home::given_project(&project.data, folder)?
            }
            _ => String::new(),
        };
        assert!(app.len() <= crate::agent_home::TEXT_BYTES_MAX);
        assert!(own.len() <= crate::agent_home::TEXT_BYTES_MAX);
        let (app, own) = (chunks(&app), chunks(&own));
        assert!(app.len() <= CHUNKS_MAX && own.len() <= CHUNKS_MAX);
        Ok(Texts {
            app,
            project: own,
            agent: Vec::new(),
            mode: match project.mode {
                Mode::ProjectOnly => context_rows::Mode::ProjectOnly,
                Mode::AppOnly => context_rows::Mode::AppOnly,
                Mode::Both => context_rows::Mode::Both,
            },
            repeated: match project.repeated {
                Repeated::LeaveOut => context_rows::Repeated::LeaveOut,
                Repeated::Keep => context_rows::Repeated::Keep,
            },
        })
    }
}

impl context_rows::Provide for TextsProvider<'_> {
    /// Serves the texts of the project the engine asked for to the context plugin, with no
    /// agent text: the engine adds a launch's agent text itself. Inputs: the caller, the
    /// project id and the agent. Output: the texts, `context_rows_caller` for another caller,
    /// `context_rows_request` for another project or any agent, or the read error's code as
    /// a failure.
    fn texts(
        &self,
        caller: &'static str,
        project: String,
        agent: Option<u64>,
    ) -> Result<Texts, Refusal> {
        if caller != CONTEXT_PLUGIN {
            return Err(Refusal::Rejected {
                code: CALLER_REFUSED.to_owned(),
            });
        }
        if project != self.project.id.as_str() || agent.is_some() {
            return Err(Refusal::Rejected {
                code: REQUEST_REFUSED.to_owned(),
            });
        }
        self.calls.set(self.calls.get().saturating_add(1));
        self.read().map_err(|error| {
            let code = error.0.clone();
            *self.error.borrow_mut() = Some(error);
            Refusal::Failed { code }
        })
    }

    fn settings(&self, _: &'static str, _: String) -> Result<StoredOrder, Refusal> {
        Err(Refusal::Rejected {
            code: REQUEST_REFUSED.to_owned(),
        })
    }

    fn save_settings(
        &self,
        _: &'static str,
        _: String,
        _: Order,
        _: Option<u64>,
    ) -> Result<(), Refusal> {
        Err(Refusal::Rejected {
            code: REQUEST_REFUSED.to_owned(),
        })
    }
}

pub(crate) mod served;
pub(crate) mod settings;

#[cfg(test)]
pub(crate) mod oracle_tests;

#[cfg(test)]
mod tests;
