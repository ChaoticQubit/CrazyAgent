use crate::coord::settings::HarnessKind;
use crate::engine::EngineError;
use crate::engine::owner::OwnerData;
#[cfg(test)]
use crate::protocol::Outcome;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

const TABLE: &str = "CREATE TABLE IF NOT EXISTS provider_retry_settings (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    choice TEXT NOT NULL CHECK(choice IN ('stop_at_once', 'retry_briefly', 'harness_default'))
)";

/// The Codex setting that turns off its feature retrying a refused connect without end, so
/// its own retry counts bound the run (DEC-163 P1).
pub const CODEX_UNBOUNDED_OFF: &str = crazyagent_plugin_model_access::retry::CODEX_UNBOUNDED_OFF;

/// The Claude Code variable that caps how many times it retries a model request.
pub const CLAUDE_MAX_RETRIES: &str = crazyagent_plugin_model_access::retry::CLAUDE_MAX_RETRIES;

/// What a harness does when its model provider fails ("When a model provider can't be
/// reached", DEC-163): no retries, the harness's own retries with no endless wait, or the
/// harness's own behaviour untouched. Before the first save it is Retry briefly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderRetry {
    StopAtOnce,
    #[default]
    RetryBriefly,
    HarnessDefault,
}

impl ProviderRetry {
    /// Every option, in the order the setting lists them.
    pub const ALL: [Self; 3] = [Self::StopAtOnce, Self::RetryBriefly, Self::HarnessDefault];
}

/// The Codex provider table a run uses: a custom one the engine builds, named by its id,
/// or Codex's built-in `openai`, which refuses any setting under `model_providers.openai`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexProvider<'a> {
    Custom(&'a str),
    BuiltIn,
}

/// The line every option shows for a listed harness: the engine has no retry switch for
/// it, so each option leaves its own retries.
pub const LISTED_OWN_RETRIES: &str = crazyagent_plugin_model_access::retry::LISTED_OWN_RETRIES;

/// One line the setting shows for one option and one harness, saying what the option does
/// to that harness (DEC-141 decision 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryNote {
    pub option: ProviderRetry,
    pub harness: HarnessKind,
    pub line: String,
}

/// The owner's read of the setting: the chosen option and the line for every option and
/// harness, so desktop and TUI show the engine's words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderRetryView {
    pub choice: ProviderRetry,
    pub notes: Vec<RetryNote>,
}

impl ProviderRetry {
    /// The `-c` settings a Codex run takes for this option. Input: the provider table the
    /// run uses. Output: the settings, in order; none under Harness default.
    pub fn codex_settings(self, provider: CodexProvider<'_>) -> Vec<String> {
        crate::model_access_plugin::retry::codex_settings(self, provider)
    }

    /// The variable a Claude Code run takes for this option. Output: its name and value, or
    /// none, which leaves Claude Code's own retries.
    pub fn claude_env(self) -> Option<(&'static str, &'static str)> {
        crate::model_access_plugin::retry::claude_env(self)
    }

    /// The line the setting shows for this option and `harness`. Output: the line.
    pub fn harness_line(self, harness: HarnessKind) -> &'static str {
        crate::model_access_plugin::retry::harness_line(self, harness)
    }
}

fn error(value: impl std::fmt::Display) -> EngineError {
    EngineError(value.to_string())
}

fn invalid() -> EngineError {
    error("provider_retry_invalid")
}

/// Creates the setting's table when it is missing. Input: the engine database. Output: Ok,
/// or the database error.
pub(crate) fn initialize(connection: &Connection) -> Result<(), EngineError> {
    connection.execute_batch(TABLE).map_err(error)
}

/// Stores the owner's choice for a test, through the settings log's projection; the engine
/// saves it only through `settings_log::owner`, which logs the save (v2.5 L10). Inputs: the
/// connection and the choice. Output: `Applied`, or the store's refusal.
#[cfg(test)]
pub(crate) fn save(connection: &Connection, choice: ProviderRetry) -> Result<Outcome, EngineError> {
    let event = crate::settings_log::Event::Retry(crate::settings_log::Saved { settings: choice });
    crate::settings_log::apply(connection, &event)?;
    Ok(Outcome::Applied)
}

/// Loads the owner's choice. Input: the engine database, writable or read-only. Output: the
/// stored choice, Retry briefly before the first save, or `provider_retry_invalid` for a
/// stored value this engine does not know, so no run acts on a guess.
pub fn load(connection: &Connection) -> Result<ProviderRetry, EngineError> {
    let stored: Option<String> = connection
        .query_row(
            "SELECT choice FROM provider_retry_settings WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(error)?;
    let Some(name) = stored else {
        return Ok(ProviderRetry::default());
    };
    serde_json::from_value(serde_json::Value::String(name)).map_err(|_| invalid())
}

/// The option a harness launch runs under: the stored choice, or Harness default, which
/// sets nothing, when the database has no such table or holds a choice this engine does not
/// know, with the cause on stderr. Input: the engine database. Output: the option.
pub fn for_launch(connection: &Connection) -> ProviderRetry {
    load(connection).unwrap_or_else(|problem| {
        eprintln!("provider_retry_unread cause={}", problem.0);
        ProviderRetry::HarnessDefault
    })
}

/// [`for_launch`] on the engine database at `database`, opened read-only for this one read.
/// Input: the database path. Output: the option.
pub fn for_launch_at(database: &std::path::Path) -> ProviderRetry {
    match Connection::open_with_flags(database, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(connection) => for_launch(&connection),
        Err(problem) => {
            eprintln!("provider_retry_unread cause={problem}");
            ProviderRetry::HarnessDefault
        }
    }
}

/// The owner read of the setting. Input: the open transaction. Output: the choice and every
/// option's line per harness, as owner data.
pub(crate) fn read(connection: &Connection) -> Result<OwnerData, EngineError> {
    Ok(OwnerData::ProviderRetry {
        settings: view(load(connection)?),
    })
}

/// The view of `choice`: it, and the line for every option and harness in list order.
pub fn view(choice: ProviderRetry) -> ProviderRetryView {
    let notes: Vec<RetryNote> = ProviderRetry::ALL
        .into_iter()
        .flat_map(|option| {
            HarnessKind::ALL.into_iter().map(move |harness| RetryNote {
                option,
                harness,
                line: option.harness_line(harness).to_owned(),
            })
        })
        .collect();
    assert_eq!(
        notes.len(),
        ProviderRetry::ALL.len() * HarnessKind::ALL.len()
    );
    ProviderRetryView { choice, notes }
}

#[cfg(all(test, target_os = "macos"))]
mod retry_perf_tests;

#[cfg(test)]
mod tests;
