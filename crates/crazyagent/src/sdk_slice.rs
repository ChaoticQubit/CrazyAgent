use std::cell::{Cell, RefCell};

use bus_gateway::{Gateway, Grants, Refusals, Switches};
use crazyagent_plugin_agent_quit as agent_quit;
use host::gateway::{HostRefusals, bundled_grants, host_refusals};
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use rusqlite::{Connection, Transaction};
use sdk::settings::{self as sdk_settings, Provide};
use sdk::{Capability, Refusal};
use sdk_host::{Bound, Providers};

use crate::engine::EngineError;
use crate::engine::owner::HostStamp;
use crate::protocol::{Cursor, Outcome};
use crate::quit_settings::{LeftRunning, OnQuit, QuitSettings};
use crate::sdk_emit::{Append, EngineEmits, TxLog};
use crate::state_log::fence::Fence;
use kernel_storage::state_log::Clock;

#[cfg(test)]
mod tests;

/// The kind of the event the host's drain writes, as the engine's log rows read it back.
#[cfg(test)]
pub(crate) use host::sdk_refusals::KIND_CALL_REFUSED;

/// Whether a body is a `CallRefused` body the engine may log: the host's rule, with the
/// bundled UI plugins as the ids this engine build trusts beside the bundled grants.
/// Input: the body bytes. Output: true when it is.
#[cfg(test)]
pub(crate) fn call_refused_closed(body: &[u8]) -> bool {
    host::sdk_refusals::call_refused_closed(body, &trusted_ui())
}

/// The UI plugin ids this engine build may name in a refusal it logs. Output: the ids.
fn trusted_ui() -> Vec<&'static str> {
    crate::plugin_sessions::BUNDLED_UI
        .iter()
        .map(|ui| ui.plugin)
        .collect()
}

/// What one drain committed: the `CallRefused` events it appended and the state revision
/// its own transaction carries, so a receipt can name it without a read after the commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Drained {
    pub(crate) appended: usize,
    pub(crate) revision: Cursor,
}

/// Appends each first-seen refusal queued in a sink as one `CallRefused` event through the
/// host's drain, behind this engine host's fence, so the event outlives the refused
/// request's rollback; an empty queue opens no transaction. Inputs: the connection, the
/// engine host and the sink. Output: what the drain committed, `None` for an empty queue,
/// or the refusal with the queue kept.
pub(crate) fn drain_refusals(
    connection: &mut Connection,
    host: &HostStamp,
    refusals: &HostRefusals,
) -> Result<Option<Drained>, EngineError> {
    let trusted = trusted_ui();
    let writer = host::sdk_refusals::Writer {
        fence: crate::state_log::hook(Fence::Engine(host.clone())),
        body: crate::state_log::engine_event,
        at_ms: u64::try_from(crate::team::now_ms()).unwrap_or(0),
        trusted: &trusted,
    };
    let drained = host::sdk_refusals::drain_refusals(connection, writer, refusals)?;
    Ok(drained.map(|drained| Drained {
        appended: drained.appended,
        revision: Cursor::new(drained.revision),
    }))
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
        editor: &editor,
        process: &host::sdk_install::InstallCaps::UNREGISTERED,
        settings: &provider,
        ..Providers::NONE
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
    fn quit(&self, _caller: &'static str) -> Result<sdk_settings::QuitSettings, Refusal> {
        Err(Refusal::Failed {
            code: "cap_provider_absent".to_owned(),
        })
    }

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
