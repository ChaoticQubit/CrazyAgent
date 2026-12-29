use std::fs::Metadata;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use kernel_storage::{StorageError, namespace::Namespace};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::record;
use crate::serving::{self, Serving};

/// The host record of the folder the app made for the demo.
const KEY: &str = "settings/demo";

/// The folder the app made for the demo, or is about to make.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Made {
    /// Where it was made.
    pub(crate) folder: String,
    /// Which folder on disk it is, none until it was made.
    pub(crate) id: Option<String>,
    /// Whether every file was written into it.
    pub(crate) whole: bool,
}

/// What tells a folder from any other on this computer, whatever its name. Input: what the
/// disk says of it, a link not followed. Output: the text, or none for anything but a folder.
fn identity(found: &Metadata) -> Option<String> {
    if !found.is_dir() {
        return None;
    }
    let since = |made: SystemTime| made.duration_since(UNIX_EPOCH).ok();
    let made = found
        .created()
        .ok()
        .and_then(since)
        .map(|age| age.as_nanos());
    #[cfg(unix)]
    let place = {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", found.dev(), found.ino())
    };
    #[cfg(not(unix))]
    let place = made?.to_string();
    Some(format!("{place}:{}", made.unwrap_or_default()))
}

/// [`identity`] of the folder at a path.
pub(crate) fn identity_at(folder: &Path) -> Option<String> {
    identity(&std::fs::symlink_metadata(folder).ok()?)
}

/// The saved record, or none before the app made a demo or when it cannot be read back.
///
/// # Errors
///
/// The store's refusal of the read.
pub(crate) fn made(tx: &Transaction<'_>) -> Result<Option<Made>, StorageError> {
    let saved = record(tx, KEY)?;
    Ok(saved.and_then(|bytes| serde_json::from_slice(&bytes).ok()))
}

/// Saves the record in a transaction of its own. Inputs: the store, the serving flag its
/// writes follow, the record and the time.
///
/// # Errors
///
/// `store_failed` when nothing was saved.
pub(crate) fn save(
    db: &mut Connection,
    serving: &Arc<Serving>,
    made: &Made,
    at_ms: u64,
) -> Result<(), &'static str> {
    let failed = || crate::session::STORE_FAILED;
    let bytes = serde_json::to_vec(made).map_err(|_| failed())?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| failed())?;
    {
        let log = serving::writing(&tx, serving);
        let host = Namespace::host();
        log.with(|appender| kernel_storage::namespace::put(appender, &host, KEY, &bytes, at_ms))
            .map_err(|_| failed())?;
        log.healthy().map_err(|_| failed())?;
    }
    tx.commit().map_err(|_| failed())
}
