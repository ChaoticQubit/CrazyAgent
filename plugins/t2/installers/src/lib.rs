#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::installer::{
    CheckWhen, HarnessUpdateSettingsSaved, InstallFromApp, OnlineLookup, Serve, UpdateMode,
    UpdateSettings,
};
use sdk::generated::storage;

/// One harness the plugin can install: the id the harness catalog uses and the npm package
/// that carries its CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub id: &'static str,
    pub package: &'static str,
}

/// Every harness the plugin installs, in the order the harness screen lists them. The
/// version is never pinned here: npm installs the latest release.
pub const TARGETS: [Target; 2] = [
    Target {
        id: "claude-code",
        package: "@anthropic-ai/claude-code",
    },
    Target {
        id: "codex",
        package: "@openai/codex",
    },
];

/// The storage key the four update choices are kept under.
pub const SETTINGS_KEY: &str = "settings";

/// The refusal code for stored settings bytes this plugin did not write.
pub const SETTINGS_INVALID: &str = "installer_settings_invalid";

/// The settings a fresh install holds: the first option of each field.
pub const DEFAULT: UpdateSettings = UpdateSettings {
    mode: UpdateMode::CheckAndUpdate,
    when: CheckWhen::OnButton,
    online: OnlineLookup::On,
    install: InstallFromApp::On,
};

const WIDTH: usize = 4;

const _: () = assert!(matches!(encode(&DEFAULT), [0, 0, 0, 0]));
const _: () = assert!(!SETTINGS_KEY.is_empty() && !TARGETS.is_empty());

/// Finds the npm package of a harness. Input: the harness id. Output: the package, or none
/// for an id this plugin does not install.
#[must_use]
pub fn package(id: &str) -> Option<&'static str> {
    TARGETS
        .iter()
        .find(|target| target.id == id)
        .map(|target| target.package)
}

trait Keep {
    fn get(&mut self, key: &str) -> Result<Option<Vec<u8>>, Refusal>;
    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal>;
    fn saved(&mut self, settings: UpdateSettings) -> Result<(), Refusal>;
}

struct Bus<'a>(&'a dyn sdk::Host);

impl Keep for Bus<'_> {
    fn get(&mut self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        storage::get(self.0, String::from(key))
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        storage::put(self.0, String::from(key), value)
    }

    fn saved(&mut self, settings: UpdateSettings) -> Result<(), Refusal> {
        sdk::generated::installer::emit_harness_update_settings_saved(
            self.0,
            &HarnessUpdateSettingsSaved { settings },
        )
    }
}

const fn encode(settings: &UpdateSettings) -> [u8; WIDTH] {
    [
        match settings.mode {
            UpdateMode::CheckAndUpdate => 0,
            UpdateMode::CheckOnly => 1,
            UpdateMode::Off => 2,
        },
        match settings.when {
            CheckWhen::OnButton => 0,
            CheckWhen::OnOpen => 1,
        },
        match settings.online {
            OnlineLookup::On => 0,
            OnlineLookup::Off => 1,
        },
        match settings.install {
            InstallFromApp::On => 0,
            InstallFromApp::Off => 1,
        },
    ]
}

fn invalid() -> Refusal {
    Refusal::Failed {
        code: String::from(SETTINGS_INVALID),
    }
}

fn decode(bytes: &[u8]) -> Result<UpdateSettings, Refusal> {
    let [mode, when, online, install] = *bytes else {
        return Err(invalid());
    };
    let settings = UpdateSettings {
        mode: match mode {
            0 => UpdateMode::CheckAndUpdate,
            1 => UpdateMode::CheckOnly,
            2 => UpdateMode::Off,
            _ => return Err(invalid()),
        },
        when: match when {
            0 => CheckWhen::OnButton,
            1 => CheckWhen::OnOpen,
            _ => return Err(invalid()),
        },
        online: match online {
            0 => OnlineLookup::On,
            1 => OnlineLookup::Off,
            _ => return Err(invalid()),
        },
        install: match install {
            0 => InstallFromApp::On,
            1 => InstallFromApp::Off,
            _ => return Err(invalid()),
        },
    };
    assert_eq!(encode(&settings), [mode, when, online, install]);
    Ok(settings)
}

fn read(keep: &mut dyn Keep) -> Result<UpdateSettings, Refusal> {
    match keep.get(SETTINGS_KEY)? {
        None => Ok(DEFAULT),
        Some(bytes) => decode(&bytes),
    }
}

fn save(keep: &mut dyn Keep, settings: UpdateSettings) -> Result<(), Refusal> {
    keep.put(SETTINGS_KEY, Vec::from(encode(&settings)))?;
    keep.saved(settings)
}

/// The installer plugin's server for the `installer` stem: it holds no state; the update
/// settings live in the plugin's own storage, read and written through the bound host.
pub struct Installer;

/// The served provider the host's generated `served()` names for the `installer` stem.
pub static INSTALLER: Installer = Installer;

impl Serve for Installer {
    /// Reads the harness update settings. Inputs: the host bound to the installer plugin
    /// and the calling plugin's id. Output: the stored settings, the defaults when none
    /// were saved, `installer_settings_invalid` for bytes this plugin did not write, or the
    /// bus refusal.
    fn settings(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
    ) -> Result<UpdateSettings, Refusal> {
        read(&mut Bus(host))
    }

    /// Saves the harness update settings and emits `HarnessUpdateSettingsSaved`. Inputs:
    /// the host bound to the installer plugin, the calling plugin's id and the settings.
    /// Output: nothing, or the bus refusal; a refused write emits nothing.
    fn save_settings(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        settings: UpdateSettings,
    ) -> Result<(), Refusal> {
        save(&mut Bus(host), settings)
    }
}

#[cfg(test)]
mod tests;
