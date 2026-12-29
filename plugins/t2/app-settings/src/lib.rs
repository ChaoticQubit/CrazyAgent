#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;
use sdk::Refusal;
use sdk::generated::app_settings::{
    AnswerDetail, FoundUpdate, Initiative, LeftRunning, NotifyChoice, OnQuit, Profile, QuitChoice,
    Serve, TurnOff, UpdateChannel,
};
use sdk::generated::{settings, update};

/// The app settings plugin's server for the `app_settings` stem: the writes a screen may
/// not reach on the kernel itself. It holds no state and passes each call to the kernel
/// through the SDK.
pub struct AppSettings;

/// The served provider the host's generated `served()` names for the `app_settings` stem.
pub static APP_SETTINGS: AppSettings = AppSettings;

/// The page every settings write belongs to.
const SWITCHBOARD: &str = "settings-ui";

/// The first-run page, which may also save the owner's profile.
const FIRST_RUN: &str = "first-run-ui";

/// The guide page, which may also hide the learning guide.
const GUIDE: &str = "guide-ui";

/// Refuses a change from any caller but the settings page. Input: the caller. Output: Ok, or
/// `app_plugin_caller`.
fn switchboard(caller: &str) -> Result<(), Refusal> {
    switchboard_or(caller, SWITCHBOARD)
}

/// [`switchboard`] that also lets one other page through. Inputs: the caller and that page.
/// Output: Ok, or `app_plugin_caller`.
fn switchboard_or(caller: &str, page: &str) -> Result<(), Refusal> {
    if caller == SWITCHBOARD || caller == page {
        return Ok(());
    }
    Err(Refusal::Rejected {
        code: String::from("app_plugin_caller"),
    })
}

impl Serve for AppSettings {
    /// Saves what team agents do on quit. Inputs: the host bound to this plugin, the
    /// calling plugin's id and the choice. Output: nothing, or the kernel's refusal.
    fn save_quit(
        &self,
        host: &dyn sdk::Host,
        caller: &'static str,
        choice: QuitChoice,
    ) -> Result<(), Refusal> {
        switchboard(caller)?;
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
        caller: &'static str,
        choice: NotifyChoice,
    ) -> Result<(), Refusal> {
        switchboard(caller)?;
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
        caller: &'static str,
    ) -> Result<Option<FoundUpdate>, Refusal> {
        switchboard(caller)?;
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
        caller: &'static str,
        channel: UpdateChannel,
    ) -> Result<(), Refusal> {
        switchboard(caller)?;
        let channel = match channel {
            UpdateChannel::Stable => update::UpdateChannel::Stable,
            UpdateChannel::Dev => update::UpdateChannel::Dev,
        };
        update::set_channel(host, channel)
    }

    /// Saves the owner's profile. Inputs: the host bound to this plugin, the calling
    /// plugin's id and the profile. Output: nothing, or the kernel's refusal.
    fn save_profile(
        &self,
        host: &dyn sdk::Host,
        caller: &'static str,
        profile: Profile,
    ) -> Result<(), Refusal> {
        switchboard_or(caller, FIRST_RUN)?;
        settings::save_profile(
            host,
            settings::Profile {
                name: profile.name,
                role: profile.role,
                bio: profile.bio,
                preferred_stack: profile.preferred_stack,
                detail: match profile.detail {
                    AnswerDetail::Terse => settings::AnswerDetail::Terse,
                    AnswerDetail::Detailed => settings::AnswerDetail::Detailed,
                },
                initiative: match profile.initiative {
                    Initiative::AskFirst => settings::Initiative::AskFirst,
                    Initiative::ActFirst => settings::Initiative::ActFirst,
                },
            },
        )
    }

    /// Hides or shows the learning guide. Inputs: the host bound to this plugin, the calling
    /// plugin's id and the choice. Output: nothing, or the kernel's refusal.
    fn hide_guide(
        &self,
        host: &dyn sdk::Host,
        caller: &'static str,
        hide: bool,
    ) -> Result<(), Refusal> {
        switchboard_or(caller, GUIDE)?;
        settings::hide_guide(host, hide)
    }

    /// Turns a plugin on or off; the served verb is confirmed by the owner. Inputs: the host
    /// bound to this plugin, the caller's id, the plugin, the state and whether its runs stop.
    /// Output: nothing, or the kernel's refusal.
    fn switch_plugin(
        &self,
        host: &dyn sdk::Host,
        caller: &'static str,
        id: String,
        on: bool,
        stop_runs: bool,
    ) -> Result<(), Refusal> {
        switchboard(caller)?;
        settings::switch_plugin(host, id, on, stop_runs)
    }

    /// Saves what happens to runs when a plugin is turned off. Inputs: the host bound to this
    /// plugin, the calling plugin's id and the choice. Output: nothing, or the refusal.
    fn save_when_off(
        &self,
        host: &dyn sdk::Host,
        caller: &'static str,
        when_off: TurnOff,
    ) -> Result<(), Refusal> {
        switchboard(caller)?;
        let when_off = match when_off {
            TurnOff::RefuseCalls => settings::TurnOff::RefuseCalls,
            TurnOff::StopRuns => settings::TurnOff::StopRuns,
        };
        settings::save_when_off(host, when_off)
    }

    /// Trusts an outside plugin by its content; the served verb is confirmed by the owner.
    /// Inputs: the host bound to this plugin, the caller's id, the plugin and its SHA-256.
    /// Output: nothing, or the kernel's refusal.
    fn trust_plugin(
        &self,
        host: &dyn sdk::Host,
        caller: &'static str,
        id: String,
        sha256: String,
    ) -> Result<(), Refusal> {
        switchboard(caller)?;
        settings::trust_plugin(host, id, sha256)
    }

    /// Removes an outside plugin; the served verb is confirmed by the owner. Inputs: the host
    /// bound to this plugin, the caller's id and the plugin. Output: nothing, or the refusal.
    fn remove_plugin(
        &self,
        host: &dyn sdk::Host,
        caller: &'static str,
        id: String,
    ) -> Result<(), Refusal> {
        switchboard(caller)?;
        settings::remove_plugin(host, id)
    }

    /// Turns Advanced off. Inputs: the host bound to this plugin and the calling plugin's id.
    /// Output: nothing, or the kernel's refusal.
    fn lock_advanced(&self, host: &dyn sdk::Host, caller: &'static str) -> Result<(), Refusal> {
        switchboard(caller)?;
        settings::lock_advanced(host)
    }

    /// Allows or stops turning essential plugins off; the served verb is confirmed by the
    /// owner. Inputs: the host bound to this plugin, the caller's id and the choice. Output:
    /// nothing, or the kernel's refusal.
    fn unlock_essential(
        &self,
        host: &dyn sdk::Host,
        caller: &'static str,
        on: bool,
    ) -> Result<(), Refusal> {
        switchboard(caller)?;
        settings::unlock_essential(host, on)
    }
}
