use crate::StorageError;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::path::{Component, Path, PathBuf};

const PATH_BYTES_MAX: usize = 1024;
const REQUEST_BYTES_MAX: usize = 128;
const FOLDERS_BYTES_MAX: usize = 1024 * 1024;

const HOME_INVALID: &str = "projects_home_path_invalid";
const ORIGIN_INVALID: &str = "home_move_origin_invalid";
const TARGET_INVALID: &str = "home_move_target_invalid";
const REQUEST_INVALID: &str = "home_move_request_invalid";
const EXCHANGE_INVALID: &str = "home_move_exchange_invalid";
const FOLDERS_INVALID: &str = "home_move_folders_invalid";

#[derive(Debug)]
pub struct PendingHome {
    pub request: String,
    pub exchange: u64,
    pub origin: PathBuf,
    pub target: PathBuf,
    pub folders: Vec<String>,
}

pub fn initialize(db: &Connection) -> Result<(), StorageError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS fs_home_saved (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
             path TEXT NOT NULL CHECK (length(CAST(path AS BLOB)) BETWEEN 1 AND 1024)
         );
         CREATE TABLE IF NOT EXISTS fs_home_pending (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
             request TEXT NOT NULL CHECK (length(CAST(request AS BLOB)) BETWEEN 1 AND 128),
             exchange INTEGER NOT NULL CHECK (exchange > 0),
             origin TEXT NOT NULL CHECK (length(CAST(origin AS BLOB)) BETWEEN 1 AND 1024),
             target TEXT NOT NULL CHECK (length(CAST(target AS BLOB)) BETWEEN 1 AND 1024),
             folders TEXT NOT NULL CHECK (length(CAST(folders AS BLOB)) BETWEEN 2 AND 1048576)
         );",
    )
    .map_err(error)
}

pub fn home(db: &Connection) -> Result<Option<PathBuf>, StorageError> {
    let saved = db
        .query_row(
            "SELECT path FROM fs_home_saved WHERE singleton = 1",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(error)?;
    saved
        .map(|saved| {
            let path = PathBuf::from(saved);
            path_text(&path, HOME_INVALID)?;
            Ok(path)
        })
        .transpose()
}

pub fn set_home(tx: &Transaction<'_>, path: &Path) -> Result<(), StorageError> {
    let path = path_text(path, HOME_INVALID)?;
    tx.execute(
        "INSERT INTO fs_home_saved (singleton, path) VALUES (1, ?1)
         ON CONFLICT (singleton) DO UPDATE SET path = excluded.path",
        [path],
    )
    .map_err(error)?;
    Ok(())
}

pub fn pending(db: &Connection) -> Result<Option<PendingHome>, StorageError> {
    let row: Option<(String, i64, String, String, String)> = db
        .query_row(
            "SELECT request, exchange, origin, target, folders
             FROM fs_home_pending WHERE singleton = 1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()
        .map_err(error)?;
    row.map(|(request, exchange, origin, target, folders)| {
        check_request(&request)?;
        let exchange = u64::try_from(exchange)
            .ok()
            .filter(|exchange| *exchange > 0)
            .ok_or_else(|| error(EXCHANGE_INVALID))?;
        let origin = PathBuf::from(origin);
        let target = PathBuf::from(target);
        path_text(&origin, ORIGIN_INVALID)?;
        path_text(&target, TARGET_INVALID)?;
        check_folders_size(&folders)?;
        let folders = serde_json::from_str(&folders).map_err(error)?;
        Ok(PendingHome {
            request,
            exchange,
            origin,
            target,
            folders,
        })
    })
    .transpose()
}

pub fn record_pending(tx: &Transaction<'_>, pending: &PendingHome) -> Result<(), StorageError> {
    check_request(&pending.request)?;
    let exchange = sqlite_exchange(pending.exchange).ok_or_else(|| error(EXCHANGE_INVALID))?;
    let origin = path_text(&pending.origin, ORIGIN_INVALID)?;
    let target = path_text(&pending.target, TARGET_INVALID)?;
    let folders = encode_folders(&pending.folders)?;
    let rows = tx
        .execute(
            "INSERT INTO fs_home_pending (singleton, request, exchange, origin, target, folders)
             VALUES (1, ?1, ?2, ?3, ?4, ?5) ON CONFLICT (singleton) DO NOTHING",
            params![pending.request, exchange, origin, target, folders],
        )
        .map_err(error)?;
    if rows == 0 {
        return Err(error("home_move_in_progress"));
    }
    Ok(())
}

pub fn clear_pending(tx: &Transaction<'_>, exchange: u64) -> Result<bool, StorageError> {
    let Some(exchange) = sqlite_exchange(exchange) else {
        return Ok(false);
    };
    let rows = tx
        .execute(
            "DELETE FROM fs_home_pending WHERE singleton = 1 AND exchange = ?1",
            [exchange],
        )
        .map_err(error)?;
    Ok(rows == 1)
}

fn path_text<'path>(path: &'path Path, code: &'static str) -> Result<&'path str, StorageError> {
    let text = path.to_str().ok_or_else(|| error(code))?;
    if !(1..=PATH_BYTES_MAX).contains(&text.len())
        || text.chars().any(char::is_control)
        || !path.is_absolute()
        || path.components().any(|part| part == Component::ParentDir)
    {
        return Err(error(code));
    }
    Ok(text)
}

fn check_request(request: &str) -> Result<(), StorageError> {
    if !(1..=REQUEST_BYTES_MAX).contains(&request.len()) {
        return Err(error(REQUEST_INVALID));
    }
    Ok(())
}

fn sqlite_exchange(exchange: u64) -> Option<i64> {
    i64::try_from(exchange)
        .ok()
        .filter(|exchange| *exchange > 0)
}

/// Encodes the ordered folder names as JSON within the store's byte limit.
/// Input is the folder list. Output is JSON or a storage error.
/// The preflight counts the minimum JSON bytes before escaping names.
fn encode_folders(folders: &[String]) -> Result<String, StorageError> {
    const QUOTES_AND_SEPARATOR_BYTES: usize = 3;
    folders
        .iter()
        .try_fold(1usize, |bytes, folder| {
            let next = bytes
                .checked_add(QUOTES_AND_SEPARATOR_BYTES)?
                .checked_add(folder.len())?;
            (next <= FOLDERS_BYTES_MAX).then_some(next)
        })
        .ok_or_else(|| error(FOLDERS_INVALID))?;
    let encoded = serde_json::to_string(folders).map_err(error)?;
    check_folders_size(&encoded)?;
    Ok(encoded)
}

fn check_folders_size(encoded: &str) -> Result<(), StorageError> {
    if !(2..=FOLDERS_BYTES_MAX).contains(&encoded.len()) {
        return Err(error(FOLDERS_INVALID));
    }
    Ok(())
}

fn error(error: impl ToString) -> StorageError {
    StorageError(error.to_string())
}

#[cfg(test)]
mod tests;
