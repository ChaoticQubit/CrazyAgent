use std::cell::{Cell, RefCell};

use bus_gateway::{Gateway, Grants, Refusals, Switches};
use crazyagent_plugin_agent_quit as agent_quit;
use host::gateway::{HostRefusals, Queued, REFUSALS_PENDING_MAX, bundled_grants, host_refusals};
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use sdk::settings::{self as sdk_settings, Provide};
use sdk::{Capability, Refusal};
use sdk_host::{Bound, Providers};
use serde::{Deserialize, Serialize};

use crate::engine::EngineError;
use crate::engine::owner::{HostStamp, failure};
use crate::protocol::{Cursor, Outcome};
use crate::quit_settings::{LeftRunning, OnQuit, QuitSettings};
use crate::sdk_emit::{Append, EngineEmits, TxLog};
use crate::state_log::Aggregate;
use crate::state_log::fence::Fence;
use kernel_storage::state_log::Clock;
use kernel_storage::state_log::Draft;

#[cfg(test)]
mod tests;

/// The kind of the event that logs a plugin's first refused call of a run, on the
/// `plugins` aggregate.
pub const KIND_CALL_REFUSED: &str = "CallRefused";

/// The schema of a `CallRefused` body.
const CALL_REFUSED_SCHEMA: u16 = 1;

/// A `CallRefused` body: the refused plugin, capability and permission, static ids only,
/// never a call input.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CallRefused {
    plugin: String,
    capability: String,
    needs: String,
}

/// Whether a body is a `CallRefused` body: exactly its three keys, a plugin id from the
/// bundled grants or the bundled UI plugins, and a capability with its permission from the
/// generated `sdk::CAPABILITIES`, so it never holds free text.
/// Input: the body bytes. Output: true when it is.
pub(crate) fn call_refused_closed(body: &[u8]) -> bool {
    let Ok(refused) = serde_json::from_slice::<CallRefused>(body) else {
        return false;
    };
    let granted = BUNDLED_GRANTS
        .iter()
        .any(|grant| grant.plugin == refused.plugin);
    let bundled_ui = crate::plugin_sessions::BUNDLED_UI
        .iter()
        .any(|ui| ui.plugin == refused.plugin);
    (granted || bundled_ui)
        && sdk::CAPABILITIES.iter().any(|capability| {
            capability.name == refused.capability && capability.needs == refused.needs
        })
}

/// What one drain committed: the `CallRefused` events it appended and the state revision
/// its own transaction carries, so a receipt can name it without a read after the commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Drained {
    pub(crate) appended: usize,
    pub(crate) revision: Cursor,
}

/// Appends each first-seen refusal queued in a sink as one `CallRefused` event, in one
/// engine-fenced transaction of its own, so the event outlives the refused request's
/// rollback; an empty queue opens no transaction. Inputs: the connection, the engine host
/// and the sink. Output: what the drain committed, `None` for an empty queue, or the
/// refusal with the queue kept.
pub(crate) fn drain_refusals(
    connection: &mut Connection,
    host: &HostStamp,
    refusals: &HostRefusals,
) -> Result<Option<Drained>, EngineError> {
    let queued = refusals.take_queued();
    if queued.is_empty() {
        return Ok(None);
    }
    let appended = append_refusals(connection, host, &queued);
    if appended.is_err() {
        refusals.requeue(queued);
    }
    appended.map(Some)
}

/// Appends queued refusals as `CallRefused` events on the `plugins` aggregate and commits.
/// Inputs: the connection, the engine host and the refusals. Output: their number and the
/// revision the transaction committed, or the fence's, the log's or SQLite's refusal.
fn append_refusals(
    connection: &mut Connection,
    host: &HostStamp,
    queued: &[Queued],
) -> Result<Drained, EngineError> {
    assert!(!queued.is_empty() && queued.len() <= REFUSALS_PENDING_MAX);
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| failure("plugin_refusal_log_begin"))?;
    let revision = {
        let mut appender = crate::state_log::own(&tx, Fence::Engine(host.clone()))?;
        let at_ms = u64::try_from(crate::team::now_ms()).unwrap_or(0);
        for (plugin, capability, needs) in queued {
            let body = serde_json::to_vec(&CallRefused {
                plugin: (*plugin).to_owned(),
                capability: (*capability).to_owned(),
                needs: (*needs).to_owned(),
            })
            .map_err(|_| failure("plugin_refusal_log_body"))?;
            assert!(
                call_refused_closed(&body),
                "the engine names only its own ids"
            );
            appender.append(&Draft {
                aggregate: Aggregate::Plugins.into(),
                kind: KIND_CALL_REFUSED,
                schema: CALL_REFUSED_SCHEMA,
                at_ms,
                body: &body,
            })?;
        }
        appender.revision()
    };
    tx.commit()
        .map_err(|_| failure("plugin_refusal_log_commit"))?;
    Ok(Drained {
        appended: queued.len(),
        revision: Cursor::new(revision),
    })
}

/// A bundled plugin's quit-save entry: what the plugin crate exports for the engine to
/// call with the host bound to it. Inputs: the host and the settings. Output: the
/// plugin's result, which the engine reads as input, never as an invariant.
pub(crate) type Entry = fn(&dyn sdk::Host, sdk_settings::QuitSettings) -> Result<(), Refusal>;

/// Saves the owner's agents-on-quit choice through the bundled agent-quit plugin, the
/// generated SDK and the bus gateway's switch and grant checks. Inputs: the request
/// transaction, the signed revision and the settings. Output: the same outcome or error as
/// a direct save, or `plugin_call_refused`.
pub(crate) fn save_quit(
    tx: &Transaction<'_>,
    revision: u64,
    settings: &QuitSettings,
) -> Result<Outcome, EngineError> {
    save_quit_with(
        agent_quit::save,
        bundled_grants(),
        crate::app_plugins::switches(),
        host_refusals(),
        tx,
        revision,
        settings,
    )
}

/// Saves the quit settings through a plugin entry with a given grant table, plugin switches
/// and refusal sink. The plugin's result is input: a refusal the gateway recorded in this
/// call is `plugin_call_refused`, one admitted host call whose result the plugin returns is
/// that result, and every other shape is `plugin_call_invalid`. Inputs: the entry, the
/// grants, the switches, the sink, the request transaction, the signed revision and the
/// settings.
pub(crate) fn save_quit_with(
    entry: Entry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &HostRefusals,
    tx: &Transaction<'_>,
    revision: u64,
    settings: &QuitSettings,
) -> Result<Outcome, EngineError> {
    let next = revision
        .checked_add(1)
        .ok_or_else(|| EngineError("revision_exhausted".to_owned()))?;
    let log = TxLog::new(tx, Append::Request { next });
    let provider = QuitProvider {
        log: &log,
        calls: Cell::new(0),
        outcome: Cell::new(None),
        error: RefCell::new(None),
    };
    let record = CallRecord {
        sink: refusals,
        refused: Cell::new(false),
    };
    let emits = EngineEmits::new(&log, Clock::System.now_ms());
    let gateway = Gateway::new(grants, &record, switches).with_emits(&emits);
    let editor = crate::sdk_editor::EditorCaps::unregistered(tx);
    let providers = Providers {
        context_rows: &host::security_caps::Absent,
        editor: &editor,
        events: &host::security_caps::Absent,
        fs: &host::security_caps::Absent,
        net: &host::security_caps::Absent,
        process: &host::sdk_install::InstallCaps::UNREGISTERED,
        message_rows: &host::security_caps::Absent,
        model_rows: &host::security_caps::Absent,
        project_rows: &host::security_caps::Absent,
        sandbox: &host::security_caps::Absent,
        secrets: &host::security_caps::Absent,
        settings: &provider,
        service: &host::security_caps::Absent,
        storage: &host::security_caps::Absent,
        update: &host::security_caps::Absent,
        workflow_graphs: &host::security_caps::Absent,
    };
    let host = Bound::new(gateway.bind(BUNDLED_GRANTS[0].plugin), &providers);
    let result = entry(&host, (*settings).into());
    log.healthy()?;
    if record.refused.get() {
        return Err(EngineError("plugin_call_refused".to_owned()));
    }
    let invalid = || Err(EngineError("plugin_call_invalid".to_owned()));
    if provider.calls.get() != 1 {
        return invalid();
    }
    match (result, provider.outcome.take(), provider.error.take()) {
        (Ok(()), Some(outcome), None) if !matches!(outcome, Outcome::Rejected { .. }) => {
            Ok(outcome)
        }
        (Err(Refusal::Rejected { code }), Some(Outcome::Rejected { code: kept }), None)
            if code == kept =>
        {
            Ok(Outcome::Rejected { code })
        }
        (Err(Refusal::Failed { code }), None, Some(error)) if code == error.0 => Err(error),
        _ => invalid(),
    }
}

/// The refusal sink one call sees: it forwards each refusal to the engine sink and keeps
/// whether the gateway refused anything in this call, so "refused" is the gateway's own
/// record, never the variant the plugin returned.
pub(crate) struct CallRecord<'s> {
    pub(crate) sink: &'s HostRefusals,
    pub(crate) refused: Cell<bool>,
}

impl Refusals for CallRecord<'_> {
    fn refused(&self, plugin: &'static str, capability: &Capability, refusal: &Refusal) {
        self.refused.set(true);
        self.sink.refused(plugin, capability, refusal);
    }
}

/// The settings provider the gateway hands an admitted quit save to: it saves through the
/// request's shared log once, counts every call, and keeps the exact outcome or error for
/// the caller.
struct QuitProvider<'l, 't, 'c> {
    log: &'l TxLog<'t, 'c>,
    calls: Cell<u32>,
    outcome: Cell<Option<Outcome>>,
    error: RefCell<Option<EngineError>>,
}

impl Provide for QuitProvider<'_, '_, '_> {
    fn save_quit(
        &self,
        _caller: &'static str,
        settings: sdk_settings::QuitSettings,
    ) -> Result<(), Refusal> {
        let calls = self.calls.get().saturating_add(1);
        self.calls.set(calls);
        if calls > 1 {
            return Err(Refusal::Failed {
                code: "plugin_call_invalid".to_owned(),
            });
        }
        match crate::settings_log::save_quit_in(self.log, &settings.into()) {
            Ok(Outcome::Applied) => {
                self.outcome.set(Some(Outcome::Applied));
                Ok(())
            }
            Ok(Outcome::Rejected { code }) => {
                self.outcome
                    .set(Some(Outcome::Rejected { code: code.clone() }));
                Err(Refusal::Rejected { code })
            }
            Ok(other) => {
                self.outcome.set(Some(other));
                Ok(())
            }
            Err(error) => {
                let code = error.0.clone();
                *self.error.borrow_mut() = Some(error);
                Err(Refusal::Failed { code })
            }
        }
    }
}

impl From<QuitSettings> for sdk_settings::QuitSettings {
    fn from(settings: QuitSettings) -> Self {
        Self {
            on_quit: match settings.on_quit {
                OnQuit::KeepRunning => sdk_settings::OnQuit::KeepRunning,
                OnQuit::Stop => sdk_settings::OnQuit::Stop,
            },
            left_running: match settings.left_running {
                LeftRunning::AfterHours => sdk_settings::LeftRunning::AfterHours,
                LeftRunning::Never => sdk_settings::LeftRunning::Never,
            },
            hours: settings.hours,
        }
    }
}

impl From<sdk_settings::QuitSettings> for QuitSettings {
    fn from(settings: sdk_settings::QuitSettings) -> Self {
        Self {
            on_quit: match settings.on_quit {
                sdk_settings::OnQuit::KeepRunning => OnQuit::KeepRunning,
                sdk_settings::OnQuit::Stop => OnQuit::Stop,
            },
            left_running: match settings.left_running {
                sdk_settings::LeftRunning::AfterHours => LeftRunning::AfterHours,
                sdk_settings::LeftRunning::Never => LeftRunning::Never,
            },
            hours: settings.hours,
        }
    }
}
