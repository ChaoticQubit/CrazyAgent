use crate::sdk_storage::HostLog;
use kernel_sandbox::settings::{
    LinuxSockets, LinuxStrict, LinuxSupervisor, SandboxSettings, StoredSandboxSettings,
};
use kernel_storage::StorageError;
use kernel_storage::namespace::{self, Namespace};
use rusqlite::Transaction;
use sdk::Refusal;
use sdk::generated::sandbox;
use sdk::settings::{self, LeftRunning, OnQuit, QuitSettings};
use serde::de::DeserializeOwned;
use serde_json::Value;

#[cfg(test)]
mod tests;

/// The namespace of the host's own settings records. A manifest refuses `_` in a plugin
/// name, so no plugin's storage reaches it.
const NAMESPACE: &str = "_host";
const QUIT_KEY: &str = "settings/quit";
const SANDBOX_KEY: &str = "settings/sandbox";
const HOURS_MIN: u16 = 1;
const HOURS_MAX: u16 = 168;
const HOURS_DEFAULT: u16 = 24;

const QUIT_DEFAULT: QuitSettings = QuitSettings {
    on_quit: OnQuit::KeepRunning,
    left_running: LeftRunning::AfterHours,
    hours: HOURS_DEFAULT,
};

const QUIT_UNREADABLE: QuitSettings = QuitSettings {
    on_quit: OnQuit::Stop,
    left_running: LeftRunning::AfterHours,
    hours: HOURS_DEFAULT,
};

/// The `settings.*` and `sandbox.*` providers over the 2.5 state.
pub struct SettingsCaps<'l, 'a, 'c> {
    log: &'l HostLog<'a, 'c>,
    at_ms: u64,
}

impl<'l, 'a, 'c> SettingsCaps<'l, 'a, 'c> {
    /// The providers over the request's log. Inputs: the log and the time a save carries.
    /// Output: the providers.
    pub fn new(log: &'l HostLog<'a, 'c>, at_ms: u64) -> Self {
        Self { log, at_ms }
    }

    fn save(&self, key: &str, value: &impl serde::Serialize) -> Result<(), Refusal> {
        let ns = Namespace::for_plugin(NAMESPACE).map_err(failed)?;
        let bytes = serde_json::to_vec(value).map_err(|_| Refusal::Failed {
            code: "host_settings_encode".to_owned(),
        })?;
        self.log
            .with(|appender| namespace::put(appender, &ns, key, &bytes, self.at_ms))
            .map_err(failed)
    }
}

fn failed(error: StorageError) -> Refusal {
    Refusal::Failed { code: error.0 }
}

fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

fn record(tx: &Transaction<'_>, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
    namespace::get(tx, &Namespace::for_plugin(NAMESPACE)?, key)
}

/// The owner's agents-on-quit setting. Input: an open transaction on the host's state.
/// Output: the saved setting; the default before the first save; "stop them" when the saved
/// record cannot be read back.
///
/// # Errors
///
/// The store's refusal of the read.
pub fn quit_settings(tx: &Transaction<'_>) -> Result<QuitSettings, StorageError> {
    let Some(bytes) = record(tx, QUIT_KEY)? else {
        return Ok(QUIT_DEFAULT);
    };
    Ok(serde_json::from_slice::<QuitSettings>(&bytes)
        .ok()
        .filter(|saved| (HOURS_MIN..=HOURS_MAX).contains(&saved.hours))
        .unwrap_or(QUIT_UNREADABLE))
}

fn field<T: DeserializeOwned>(settings: &Value, name: &str, strictest: T) -> T {
    settings
        .get(name)
        .and_then(|word| serde_json::from_value(word.clone()).ok())
        .unwrap_or(strictest)
}

/// The owner's sandbox settings and their version, the source every launch reads. Input: an
/// open transaction on the host's state. Output: the saved settings; 2.4.4's defaults at
/// version 0 before the first save; for a field that cannot be read back, its strictest
/// value.
///
/// # Errors
///
/// The store's refusal of the read.
pub fn sandbox_settings(tx: &Transaction<'_>) -> Result<StoredSandboxSettings, StorageError> {
    let Some(bytes) = record(tx, SANDBOX_KEY)? else {
        return Ok(StoredSandboxSettings::default());
    };
    let saved: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let settings = &saved["settings"];
    Ok(StoredSandboxSettings {
        settings: SandboxSettings {
            linux_sockets: field(settings, "linux_sockets", LinuxSockets::Refuse),
            linux_supervisor: field(settings, "linux_supervisor", LinuxSupervisor::On),
            linux_strict: field(settings, "linux_strict", LinuxStrict::On),
        },
        version: saved["version"].as_u64().unwrap_or(0),
    })
}

impl settings::Provide for SettingsCaps<'_, '_, '_> {
    fn save_quit(&self, _: &'static str, settings: QuitSettings) -> Result<(), Refusal> {
        if !(HOURS_MIN..=HOURS_MAX).contains(&settings.hours) {
            return Err(rejected("quit_settings_invalid"));
        }
        self.save(QUIT_KEY, &settings)
    }

    fn quit(&self, _: &'static str) -> Result<QuitSettings, Refusal> {
        quit_settings(self.log.tx()).map_err(failed)
    }
}

impl sandbox::Provide for SettingsCaps<'_, '_, '_> {
    fn save_settings(
        &self,
        _: &'static str,
        settings: sandbox::SandboxSettings,
        version: u64,
    ) -> Result<(), Refusal> {
        let current = sandbox_settings(self.log.tx()).map_err(failed)?.version;
        if current != version {
            return Err(rejected("stale_revision"));
        }
        let next = version
            .checked_add(1)
            .ok_or_else(|| rejected("revision_exhausted"))?;
        self.save(
            SANDBOX_KEY,
            &StoredSandboxSettings {
                settings: kernel_settings(settings),
                version: next,
            },
        )
    }

    fn settings(&self, _: &'static str) -> Result<sandbox::StoredSandboxSettings, Refusal> {
        let stored = sandbox_settings(self.log.tx()).map_err(failed)?;
        Ok(sandbox::StoredSandboxSettings {
            settings: sdk_settings(stored.settings),
            version: stored.version,
        })
    }
}

fn sdk_settings(settings: SandboxSettings) -> sandbox::SandboxSettings {
    sandbox::SandboxSettings {
        linux_sockets: match settings.linux_sockets {
            LinuxSockets::TcpOnly => sandbox::LinuxSockets::TcpOnly,
            LinuxSockets::Refuse => sandbox::LinuxSockets::Refuse,
            LinuxSockets::TcpPorts => sandbox::LinuxSockets::TcpPorts,
        },
        linux_supervisor: match settings.linux_supervisor {
            LinuxSupervisor::On => sandbox::LinuxSupervisor::On,
            LinuxSupervisor::Off => sandbox::LinuxSupervisor::Off,
        },
        linux_strict: match settings.linux_strict {
            LinuxStrict::Off => sandbox::LinuxStrict::Off,
            LinuxStrict::On => sandbox::LinuxStrict::On,
        },
    }
}

fn kernel_settings(settings: sandbox::SandboxSettings) -> SandboxSettings {
    SandboxSettings {
        linux_sockets: match settings.linux_sockets {
            sandbox::LinuxSockets::TcpOnly => LinuxSockets::TcpOnly,
            sandbox::LinuxSockets::Refuse => LinuxSockets::Refuse,
            sandbox::LinuxSockets::TcpPorts => LinuxSockets::TcpPorts,
        },
        linux_supervisor: match settings.linux_supervisor {
            sandbox::LinuxSupervisor::On => LinuxSupervisor::On,
            sandbox::LinuxSupervisor::Off => LinuxSupervisor::Off,
        },
        linux_strict: match settings.linux_strict {
            sandbox::LinuxStrict::Off => LinuxStrict::Off,
            sandbox::LinuxStrict::On => LinuxStrict::On,
        },
    }
}
