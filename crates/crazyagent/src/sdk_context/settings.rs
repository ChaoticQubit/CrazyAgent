use std::cell::{Cell, RefCell};

use super::{CALLER_REFUSED, CONTEXT_PLUGIN, REQUEST_REFUSED};
use crate::engine::EngineError;
use crate::engine::owner::transport::process::{save_settings_at, stored_settings};
use crate::instruction_files::{EditDelivery, Mode, Repeated, Settings};
use crate::protocol::ProjectId;
use crate::sdk_slice::{CallRecord, EngineRefusals};
use bus_gateway::{Gateway, Grants, Switches};
use crazyagent_plugin_context::{BUDGET, BUDGET_FIXED};
use rusqlite::Transaction;
use sdk::Refusal;
use sdk::generated::context_rows::{self, Order, StoredOrder, Texts};
use sdk_host::{Bound, Providers};

/// The context plugin's settings read entry. Inputs: the host and the project id. Output:
/// the stored order with its version, which the engine reads as input.
pub(crate) type SettingsEntry = fn(&dyn sdk::Host, String) -> Result<StoredOrder, Refusal>;

/// The context plugin's settings save entry. Inputs: the host, the project id, the order
/// and the version the owner read. Output: the plugin's result, read as input.
pub(crate) type SaveEntry = fn(&dyn sdk::Host, String, Order, Option<u64>) -> Result<(), Refusal>;

/// What the owner asked one save to store: the whole settings, whose transcripts and Edit
/// with AI choices the order does not carry, and the version the owner read.
struct Save {
    settings: Settings,
    version: Option<u64>,
}

/// The `context_rows` provider of one owner settings read or save, in the owner request's
/// transaction: it answers only the context plugin, only the project and version the
/// owner named, serves one call, and keeps what it served or the engine error for the
/// caller.
pub(crate) struct SettingsProvider<'t, 'c> {
    tx: &'t Transaction<'c>,
    project: &'t ProjectId,
    save: Option<Save>,
    calls: Cell<u32>,
    served: Cell<Option<(Settings, u64)>>,
    error: RefCell<Option<EngineError>>,
}

impl<'t, 'c> SettingsProvider<'t, 'c> {
    /// A provider that serves one settings read. Inputs: the transaction and the project.
    /// Output: it.
    pub(crate) fn read(tx: &'t Transaction<'c>, project: &'t ProjectId) -> Self {
        Self::new(tx, project, None)
    }

    /// A provider that serves one settings save. Inputs: the immediate transaction, the
    /// project, the settings and the version the owner read. Output: it.
    pub(crate) fn save(
        tx: &'t Transaction<'c>,
        project: &'t ProjectId,
        settings: Settings,
        version: Option<u64>,
    ) -> Self {
        Self::new(tx, project, Some(Save { settings, version }))
    }

    fn new(tx: &'t Transaction<'c>, project: &'t ProjectId, save: Option<Save>) -> Self {
        Self {
            tx,
            project,
            save,
            calls: Cell::new(0),
            served: Cell::new(None),
            error: RefCell::new(None),
        }
    }

    /// The calls served so far. Output: the count.
    pub(crate) fn calls(&self) -> u32 {
        self.calls.get()
    }

    /// Refuses a call from any plugin but the context plugin, or for another project.
    /// Inputs: the caller and the project id. Output: nothing, or the refusal.
    fn admit(&self, caller: &str, project: &str) -> Result<(), Refusal> {
        if caller != CONTEXT_PLUGIN {
            return Err(rejected(CALLER_REFUSED));
        }
        if project != self.project.as_str() {
            return Err(rejected(REQUEST_REFUSED));
        }
        Ok(())
    }

    /// Counts one served call and keeps its result for the caller. Input: the result.
    /// Output: nothing, or the engine error's code as a failure.
    fn serve(&self, result: Result<(Settings, u64), EngineError>) -> Result<(), Refusal> {
        self.calls.set(self.calls.get().saturating_add(1));
        match result {
            Ok(served) => {
                self.served.set(Some(served));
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

impl context_rows::Provide for SettingsProvider<'_, '_> {
    fn texts(&self, _: &'static str, _: String, _: Option<u64>) -> Result<Texts, Refusal> {
        Err(rejected(REQUEST_REFUSED))
    }

    /// Serves the stored settings of the project the owner read to the context plugin.
    /// Inputs: the caller and the project id. Output: the order with its version, a
    /// refusal for another caller, project or a save provider, or the read error's code.
    fn settings(&self, caller: &'static str, project: String) -> Result<StoredOrder, Refusal> {
        self.admit(caller, &project)?;
        if self.save.is_some() {
            return Err(rejected(REQUEST_REFUSED));
        }
        self.serve(stored_settings(self.tx, self.project))?;
        let (stored, version) = self.served.get().expect("a served read keeps what it read");
        Ok(StoredOrder {
            order: order(stored),
            version,
        })
    }

    /// Saves the order the context plugin sends for the project and version the owner
    /// named, with the owner's other settings, as the owner save stored them. Inputs: the
    /// caller, the project id, the order and the version. Output: nothing, a refusal for
    /// another caller, project, version or budget, or the save error's code.
    fn save_settings(
        &self,
        caller: &'static str,
        project: String,
        order: Order,
        version: Option<u64>,
    ) -> Result<(), Refusal> {
        self.admit(caller, &project)?;
        let Some(save) = &self.save else {
            return Err(rejected(REQUEST_REFUSED));
        };
        if version != save.version {
            return Err(rejected(REQUEST_REFUSED));
        }
        if order.budget != BUDGET {
            return Err(rejected(BUDGET_FIXED));
        }
        let settings = Settings {
            mode: mode(order.mode),
            edits: edits(order.edits),
            repeated: repeated(order.repeated),
            ..save.settings
        };
        self.serve(
            save_settings_at(self.tx, self.project, settings, version).map(|read| (settings, read)),
        )
    }
}

/// A rejection with a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// The order of stored settings: the fields the context plugin owns, with the fixed
/// budget. Input: the settings. Output: the order.
pub(crate) fn order(settings: Settings) -> Order {
    Order {
        mode: match settings.mode {
            Mode::ProjectOnly => context_rows::Mode::ProjectOnly,
            Mode::AppOnly => context_rows::Mode::AppOnly,
            Mode::Both => context_rows::Mode::Both,
        },
        repeated: match settings.repeated {
            Repeated::LeaveOut => context_rows::Repeated::LeaveOut,
            Repeated::Keep => context_rows::Repeated::Keep,
        },
        edits: match settings.edits {
            EditDelivery::NextMessage => context_rows::Edits::NextMessage,
            EditDelivery::Restart => context_rows::Edits::Restart,
            EditDelivery::Badge => context_rows::Edits::Badge,
        },
        budget: BUDGET,
    }
}

/// The engine mode of an order's mode. Input: the order's mode. Output: the engine's.
pub(crate) fn mode(mode: context_rows::Mode) -> Mode {
    match mode {
        context_rows::Mode::ProjectOnly => Mode::ProjectOnly,
        context_rows::Mode::AppOnly => Mode::AppOnly,
        context_rows::Mode::Both => Mode::Both,
    }
}

/// The engine edit delivery of an order's edits. Input: the order's edits. Output: the
/// engine's.
pub(crate) fn edits(edits: context_rows::Edits) -> EditDelivery {
    match edits {
        context_rows::Edits::NextMessage => EditDelivery::NextMessage,
        context_rows::Edits::Restart => EditDelivery::Restart,
        context_rows::Edits::Badge => EditDelivery::Badge,
    }
}

/// The engine repeated choice of an order's. Input: the order's choice. Output: the
/// engine's.
pub(crate) fn repeated(repeated: context_rows::Repeated) -> Repeated {
    match repeated {
        context_rows::Repeated::LeaveOut => Repeated::LeaveOut,
        context_rows::Repeated::Keep => Repeated::Keep,
    }
}

/// Runs one plugin entry with the host bound to the context plugin and the provider as its
/// only `context_rows` provider, on the calling thread. Inputs: the grants, the switches,
/// the sink, the provider and the call. Output: the entry's result, or
/// `plugin_call_refused` when the gateway refused a call.
fn bound<T>(
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    provider: &SettingsProvider<'_, '_>,
    call: impl FnOnce(&dyn sdk::Host) -> T,
) -> Result<T, EngineError> {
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
    let result = call(&host);
    if record.refused.get() {
        return Err(EngineError("plugin_call_refused".to_owned()));
    }
    Ok(result)
}

/// The refusal of a plugin answer the engine does not take. Output: the error.
fn invalid<T>() -> Result<T, EngineError> {
    Err(EngineError("plugin_call_invalid".to_owned()))
}

/// Reads a project's instruction settings through the bundled context plugin in the owner
/// request's transaction. Inputs: the transaction and the project. Output: the settings
/// with their version, as the 2.4.4 owner read gave them, or the plugin call codes.
pub(crate) fn settings(
    tx: &Transaction<'_>,
    project: &ProjectId,
) -> Result<(Settings, u64), EngineError> {
    settings_with(
        crazyagent_plugin_context::settings,
        crate::sdk_slice::bundled_grants(),
        crate::app_plugins::switches(),
        crate::sdk_slice::engine_refusals(),
        &SettingsProvider::read(tx, project),
    )
}

/// Reads the settings through a plugin entry with given grants, switches, sink and
/// provider. The plugin's answer is input: one served read whose order and version are what
/// the provider served is that read; a failure whose code is the kept error is that error;
/// every other shape is `plugin_call_invalid`. Inputs: the entry, the grants, the switches,
/// the sink and the provider. Output: the settings with their version, or the error.
pub(crate) fn settings_with(
    entry: SettingsEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    provider: &SettingsProvider<'_, '_>,
) -> Result<(Settings, u64), EngineError> {
    let project = provider.project.as_str().to_owned();
    let result = bound(grants, switches, refusals, provider, |host| {
        entry(host, project)
    })?;
    if provider.calls() != 1 {
        return invalid();
    }
    match (result, provider.served.take(), provider.error.take()) {
        (Ok(stored), Some((settings, version)), None)
            if stored
                == (StoredOrder {
                    order: order(settings),
                    version,
                }) =>
        {
            Ok((settings, version))
        }
        (Err(Refusal::Failed { code }), None, Some(error)) if code == error.0 => Err(error),
        _ => invalid(),
    }
}

/// Saves a project's instruction settings through the bundled context plugin in the owner
/// request's immediate transaction. Inputs: the transaction, the project, the settings and
/// the version the owner read. Output: the settings written and the version the save read,
/// or the 2.4.4 save codes, `context_budget_fixed` and the plugin call codes.
pub(crate) fn save_settings(
    tx: &Transaction<'_>,
    project: &ProjectId,
    settings: Settings,
    version: Option<u64>,
) -> Result<(Settings, u64), EngineError> {
    save_settings_with(
        crazyagent_plugin_context::save,
        crate::sdk_slice::bundled_grants(),
        crate::app_plugins::switches(),
        crate::sdk_slice::engine_refusals(),
        &SettingsProvider::save(tx, project, settings, version),
    )
}

/// Saves the settings through a plugin entry with given grants, switches, sink and
/// provider. The plugin's answer is input: a budget refusal before any call is
/// `context_budget_fixed`; one served save is the settings it wrote and the version it
/// read; a failure whose code is the kept error is that error; every other shape is
/// `plugin_call_invalid`. Inputs: the entry, the grants, the switches, the sink and the
/// provider. Output: the settings written and the version read, or the error.
pub(crate) fn save_settings_with(
    entry: SaveEntry,
    grants: &Grants,
    switches: &dyn Switches,
    refusals: &EngineRefusals,
    provider: &SettingsProvider<'_, '_>,
) -> Result<(Settings, u64), EngineError> {
    let Some(save) = &provider.save else {
        return invalid();
    };
    let project = provider.project.as_str().to_owned();
    let (sent, version) = (order(save.settings), save.version);
    let result = bound(grants, switches, refusals, provider, |host| {
        entry(host, project, sent, version)
    })?;
    match (
        provider.calls(),
        result,
        provider.served.take(),
        provider.error.take(),
    ) {
        (0, Err(Refusal::Rejected { code }), None, None) if code == BUDGET_FIXED => {
            Err(EngineError(code))
        }
        (1, Ok(()), Some(saved), None) => Ok(saved),
        (1, Err(Refusal::Failed { code }), None, Some(error)) if code == error.0 => Err(error),
        _ => invalid(),
    }
}
