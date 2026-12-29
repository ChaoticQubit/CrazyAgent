use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kernel_processes::update::{self as feeds, Channel};
use tauri::{AppHandle, Runtime, Url};
use tauri_plugin_updater::{Error, Update, UpdaterExt};
use tokio::sync::Notify;

#[cfg(test)]
#[path = "release_tests.rs"]
pub(super) mod tests;

const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

/// Where releases are read from, which key must have signed them, and which installed app an
/// install replaces: the running one when none is named.
pub struct Source {
    pub channel: Channel,
    pub endpoint: String,
    pub key: String,
    pub executable: Option<PathBuf>,
}

impl Source {
    /// The released feed of a channel, checked against the key compiled into this build.
    /// Input: the channel. Output: the source, or `update_key_missing`.
    pub fn published(channel: Channel) -> Result<Self, &'static str> {
        Ok(Self {
            channel,
            endpoint: channel.desktop_manifest_url().to_owned(),
            key: feeds::public_key().map_err(|error| error.code)?,
            executable: None,
        })
    }
}

/// Tells a channel with no release apart from a failing feed, which the updater reports alike.
/// Input: the source. Output: `update_<channel>_not_published` on a 404, else
/// `update_check_failed`.
async fn unpublished(source: &Source) -> &'static str {
    let (address, channel) = (source.endpoint.clone(), source.channel);
    let fetch = move || {
        let mut discarded = std::io::sink();
        feeds::download(
            &address,
            &mut discarded,
            feeds::MANIFEST_BYTES_MAX,
            CHECK_TIMEOUT,
        )
    };
    let answered = tauri::async_runtime::spawn_blocking(fetch).await;
    let missing = matches!(answered, Ok(Err(refused)) if refused.code == "update_download_missing");
    if missing {
        feeds::not_published(channel).code
    } else {
        "update_check_failed"
    }
}

/// The release a source names that is newer than this app.
///
/// Inputs: the app and the source. Output: the release, none when this app is current or
/// newer, `update_<channel>_not_published` or `update_check_failed`.
pub async fn find<R: Runtime>(
    app: &AppHandle<R>,
    source: &Source,
) -> Result<Option<Update>, &'static str> {
    let endpoint: Url = source.endpoint.parse().map_err(|_| "update_check_failed")?;
    let mut builder = app
        .updater_builder()
        .pubkey(source.key.as_str())
        .timeout(CHECK_TIMEOUT)
        .endpoints(vec![endpoint])
        .map_err(|_| "update_check_failed")?;
    if let Some(executable) = &source.executable {
        builder = builder.executable_path(executable);
    }
    let updater = builder.build().map_err(|_| "update_check_failed")?;
    match updater.check().await {
        Ok(found) => Ok(found),
        Err(Error::ReleaseNotFound) => Err(unpublished(source).await),
        Err(_) => Err("update_check_failed"),
    }
}

/// The refusal code of a failed download, verification or install. Input: the updater's
/// error. Output: the code.
fn code_of(error: &Error) -> &'static str {
    match error {
        Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_) => {
            "update_signature_invalid"
        }
        Error::SignedVersionMismatch { .. } => "update_signed_version_mismatch",
        Error::MissingSignedVersion => "update_signature_unversioned",
        _ => "update_download_failed",
    }
}

/// Downloads a release and verifies its signature and signed version, holding it in memory.
/// Nothing on disk changes.
///
/// Inputs: the release and a listener told the bytes so far and the announced size. Output:
/// the verified bytes, `update_too_large`, `update_download_failed` or a signature code.
pub async fn download(
    update: &mut Update,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<Vec<u8>, &'static str> {
    update.timeout = Some(DOWNLOAD_TIMEOUT);
    let too_large = Notify::new();
    let over = AtomicBool::new(false);
    let mut downloaded: u64 = 0;
    let fetch = update.download(
        |chunk, total| {
            downloaded = downloaded.saturating_add(chunk as u64);
            if downloaded > feeds::DOWNLOAD_BYTES_MAX
                || total.is_some_and(|total| total > feeds::DOWNLOAD_BYTES_MAX)
            {
                over.store(true, Ordering::Relaxed);
                too_large.notify_one();
            } else {
                progress(downloaded, total);
            }
        },
        || {},
    );
    tokio::select! {
        biased;
        () = too_large.notified() => Err("update_too_large"),
        result = fetch => match result {
            _ if over.load(Ordering::Relaxed) => Err("update_too_large"),
            other => other.map_err(|error| code_of(&error)),
        },
    }
}

/// Verifies the bytes again and replaces the installed app with them.
///
/// Inputs: the release and its bytes. Output: nothing, a signature code with the app
/// untouched, or `update_install_failed`.
pub fn install(update: &Update, bytes: &[u8]) -> Result<(), &'static str> {
    update.verify(bytes).map_err(|error| code_of(&error))?;
    update.install(bytes).map_err(|_| "update_install_failed")
}
