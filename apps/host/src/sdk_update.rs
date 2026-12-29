use crate::security_caps::absent;
use kernel_processes::service::link_cli;
use kernel_processes::update::{
    Channel, MANIFEST_BYTES_MAX, UpdateError, download, is_newer, not_published, read_channel,
    write_channel,
};
use kernel_processes::version::VERSION;
use sdk::Refusal;
use sdk::generated::update;
use serde::Deserialize;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(test)]
mod tests;

const CHECK_TIMEOUT: Duration = Duration::from_secs(8);
const NOTES_CHARS_MAX: usize = 4000;
const VERSION_BYTES_MAX: usize = 64;

/// The fields a check reads from the release feed the app's updater installs from.
#[derive(Deserialize)]
struct Feed {
    version: String,
    notes: Option<String>,
}

/// The `update.*` provider: the channel saved in the host's state root, and whether the
/// release feed of that channel names a newer version. It installs nothing: `update.install`
/// and `update.restart` answer once the owner confirmed them and the desktop app carries them
/// out, and `update.progress` answers `unavailable`, which the app replaces with its own.
pub struct UpdateCaps<'a> {
    state_root: &'a Path,
    feed: fn(Channel) -> String,
}

impl<'a> UpdateCaps<'a> {
    /// The provider over a state root, reading the released app's feed. Input: the folder.
    /// Output: the provider.
    pub fn new(state_root: &'a Path) -> Self {
        Self {
            state_root,
            feed: |channel| channel.desktop_manifest_url().to_owned(),
        }
    }

    fn channel(&self) -> Result<Channel, Refusal> {
        read_channel(self.state_root).map_err(refusal)
    }
}

fn refusal(error: UpdateError) -> Refusal {
    Refusal::Failed {
        code: error.code.to_owned(),
    }
}

fn sdk_channel(channel: Channel) -> update::UpdateChannel {
    match channel {
        Channel::Stable => update::UpdateChannel::Stable,
        Channel::Dev => update::UpdateChannel::Dev,
    }
}

impl update::Provide for UpdateCaps<'_> {
    fn settings(&self, _: &'static str) -> Result<update::UpdateSettings, Refusal> {
        Ok(update::UpdateSettings {
            current_version: VERSION.to_owned(),
            channel: sdk_channel(self.channel()?),
        })
    }

    fn check(&self, _: &'static str) -> Result<Option<update::AvailableUpdate>, Refusal> {
        let channel = self.channel()?;
        let mut bytes = Vec::new();
        download(
            &(self.feed)(channel),
            &mut bytes,
            MANIFEST_BYTES_MAX,
            CHECK_TIMEOUT,
        )
        .map_err(|error| match error.code {
            "update_download_missing" => refusal(not_published(channel)),
            _ => refusal(error),
        })?;
        let feed: Feed = serde_json::from_slice(&bytes).map_err(|_| Refusal::Failed {
            code: "update_manifest_invalid".to_owned(),
        })?;
        if !is_newer(&feed.version, VERSION).map_err(refusal)? {
            return Ok(None);
        }
        Ok(Some(update::AvailableUpdate {
            version: feed.version,
            current_version: VERSION.to_owned(),
            notes: feed
                .notes
                .map(|notes| notes.chars().take(NOTES_CHARS_MAX).collect()),
        }))
    }

    fn set_channel(&self, _: &'static str, channel: update::UpdateChannel) -> Result<(), Refusal> {
        let channel = match channel {
            update::UpdateChannel::Stable => Channel::Stable,
            update::UpdateChannel::Dev => Channel::Dev,
        };
        write_channel(self.state_root, channel).map_err(refusal)
    }

    fn progress(&self, _: &'static str) -> Result<update::UpdateProgress, Refusal> {
        Ok(update::UpdateProgress {
            stage: update::UpdateStage::Unavailable,
            version: None,
            downloaded: 0,
            total: None,
            failure: None,
        })
    }

    fn install(&self, _: &'static str, version: String) -> Result<(), Refusal> {
        let newer =
            version.len() <= VERSION_BYTES_MAX && is_newer(&version, VERSION).map_err(refusal)?;
        newer.then_some(()).ok_or_else(|| Refusal::Failed {
            code: "update_not_newer".to_owned(),
        })
    }

    fn restart(&self, _: &'static str) -> Result<(), Refusal> {
        Ok(())
    }

    fn link_cli(&self, _: &'static str) -> Result<String, Refusal> {
        let var = |name: &str| std::env::var_os(name);
        link_terminal(std::env::current_exe().ok(), var("HOME"), var("APPDIR"))
    }

    fn restart_engine(&self, _: &'static str) -> Result<(), Refusal> {
        Err(absent())
    }
}

/// Links `~/.local/bin/crazyagent` to the `crazyagent` command that ships beside the host, as
/// 2.4.4 linked its command line tool. A file there that is not a link is kept.
///
/// Inputs: the host executable, the home folder and the AppImage mount, if the app runs from
/// one. Output: the link's path, `update_link_cli_failed`, or `update_link_cli_unserved` on
/// Windows and from an AppImage, whose files vanish when it closes.
pub(crate) fn link_terminal(
    host: Option<PathBuf>,
    home: Option<OsString>,
    appimage: Option<OsString>,
) -> Result<String, Refusal> {
    let refused = |code: &str| Refusal::Failed {
        code: code.to_owned(),
    };
    if cfg!(windows) || appimage.is_some() {
        return Err(refused("update_link_cli_unserved"));
    }
    let failed = || refused("update_link_cli_failed");
    let tool = host
        .and_then(|host| host.canonicalize().ok())
        .ok_or_else(failed)?
        .with_file_name(format!("crazyagent{}", std::env::consts::EXE_SUFFIX));
    let home = home.filter(|home| !home.is_empty()).ok_or_else(failed)?;
    let bin = PathBuf::from(home).join(".local").join("bin");
    let link = link_cli(&tool, &bin).map_err(|_| failed())?;
    Ok(link.display().to_string())
}
