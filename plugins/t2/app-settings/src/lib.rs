#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use sdk::Refusal;
use sdk::generated::app_settings::{
    FoundUpdate, LeftRunning, NotifyChoice, OnQuit, QuitChoice, Serve, UpdateChannel,
};
use sdk::generated::{settings, update};

/// The app settings plugin's server for the `app_settings` stem: the writes a screen may
/// not reach on the kernel itself. It holds no state and passes each call to the kernel
/// through the SDK.
pub struct AppSettings;

/// The served provider the host's generated `served()` names for the `app_settings` stem.
pub static APP_SETTINGS: AppSettings = AppSettings;

impl Serve for AppSettings {
    /// Saves what team agents do on quit. Inputs: the host bound to this plugin, the
    /// calling plugin's id and the choice. Output: nothing, or the kernel's refusal.
    fn save_quit(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        choice: QuitChoice,
    ) -> Result<(), Refusal> {
        settings::save_quit(
            host,
            settings::QuitSettings {
                on_quit: match choice.on_quit {
                    OnQuit::KeepRunning => settings::OnQuit::KeepRunning,
                    OnQuit::Stop => settings::OnQuit::Stop,
                },
                left_running: match choice.left_running {
                    LeftRunning::AfterHours => settings::LeftRunning::AfterHours,
                    LeftRunning::Never => settings::LeftRunning::Never,
                },
                hours: choice.hours,
            },
        )
    }

    /// Saves which notifications the app sends. Inputs: the host bound to this plugin, the
    /// calling plugin's id and the choice. Output: nothing, or the kernel's refusal.
    fn save_notify(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        choice: NotifyChoice,
    ) -> Result<(), Refusal> {
        settings::save_notify(
            host,
            settings::NotifySettings {
                questions: choice.questions,
                finished: choice.finished,
            },
        )
    }

    /// Asks the release feed for a newer version. Inputs: the host bound to this plugin and
    /// the calling plugin's id. Output: the newer version, none when this one is current, or
    /// the kernel's refusal.
    fn check_update(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
    ) -> Result<Option<FoundUpdate>, Refusal> {
        Ok(update::check(host)?.map(|found| FoundUpdate {
            version: found.version,
            current_version: found.current_version,
            notes: found.notes,
        }))
    }

    /// Changes the update channel; the served verb is confirmed by the owner. Inputs: the
    /// host bound to this plugin, the calling plugin's id and the channel. Output: nothing,
    /// or the kernel's refusal.
    fn set_channel(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        channel: UpdateChannel,
    ) -> Result<(), Refusal> {
        let channel = match channel {
            UpdateChannel::Stable => update::UpdateChannel::Stable,
            UpdateChannel::Dev => update::UpdateChannel::Dev,
        };
        update::set_channel(host, channel)
    }
}
