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
const FOLDER_NAME_INVALID: &str = "home_folder_name_invalid";
const PROJECT_RECORD_INVALID: &str = "move_project_record_invalid";

#[derive(Debug)]
pub struct PendingHome {
    pub request: String,
    pub exchange: u64,
    pub origin: PathBuf,
    pub target: PathBuf,
    pub folders: Vec<String>,
}

/// How a project move lands its folder: moved, so the origin goes, or copied, so it stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveMode {
    Move,
    Copy,
}

/// The one project move in flight: the request and exchange that asked for it, the project,
/// the kernel-held folder it leaves and the folder under the home it lands in, and how.
#[derive(Debug, Clone)]
pub struct ProjectPending {
    pub request: String,
    pub exchange: u64,
    pub project: String,
    pub origin: PathBuf,
    pub target: PathBuf,
    pub mode: MoveMode,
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
         );
         CREATE TABLE IF NOT EXISTS fs_home_project_moves (
             exchange INTEGER PRIMARY KEY CHECK (exchange > 0),
             request TEXT NOT NULL CHECK (length(CAST(request AS BLOB)) BETWEEN 1 AND 128),
             project TEXT NOT NULL UNIQUE
                 CHECK (length(CAST(project AS BLOB)) BETWEEN 1 AND 128),
             origin TEXT NOT NULL CHECK (length(CAST(origin AS BLOB)) BETWEEN 1 AND 1024),
             target TEXT NOT NULL CHECK (length(CAST(target AS BLOB)) BETWEEN 1 AND 1024),
             mode TEXT NOT NULL CHECK (mode IN ('move', 'copy'))
         );
         CREATE TABLE IF NOT EXISTS fs_home_places (
             name TEXT PRIMARY KEY COLLATE NOCASE
                 CHECK (length(CAST(name AS BLOB)) BETWEEN 1 AND 255),
             path TEXT NOT NULL UNIQUE CHECK (length(CAST(path AS BLOB)) BETWEEN 1 AND 1024)
         );",
    )
    .map_err(error)?;
    super::landing::initialize(db)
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
    if !pending
        .folders
        .iter()
        .all(|name| super::watch::plain_name(name))
    {
        return Err(error(FOLDER_NAME_INVALID));
    }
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

/// Reads the oldest project move on record. Input: the store. Output: it, None, or the code
/// of the first field out of bounds in any record.
pub fn project_pending(db: &Connection) -> Result<Option<ProjectPending>, StorageError> {
    Ok(project_pendings(db)?.into_iter().next())
}

/// Reads the project move on record for one project. Inputs: the store and the project id.
/// Output: as [`project_pending`].
pub fn project_pending_of(
    db: &Connection,
    project: &str,
) -> Result<Option<ProjectPending>, StorageError> {
    let held = project_pendings(db)?;
    Ok(held.into_iter().find(|pending| pending.project == project))
}

/// Reads every project move on record, oldest first, each field checked as a record checks
/// it. Input: the store. Output: the records, or the code of the first field out of bounds.
pub fn project_pendings(db: &Connection) -> Result<Vec<ProjectPending>, StorageError> {
    let mut statement = db
        .prepare(
            "SELECT request, exchange, project, origin, target, mode
             FROM fs_home_project_moves ORDER BY exchange",
        )
        .map_err(error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })
        .map_err(error)?;
    rows.map(|row| {
        let (request, exchange, project, origin, target, mode) = row.map_err(error)?;
        check_request(&request)?;
        let exchange = u64::try_from(exchange)
            .ok()
            .filter(|exchange| *exchange > 0)
            .ok_or_else(|| error(EXCHANGE_INVALID))?;
        check_project(&project)?;
        let origin = PathBuf::from(origin);
        let target = PathBuf::from(target);
        path_text(&origin, ORIGIN_INVALID)?;
        path_text(&target, TARGET_INVALID)?;
        let mode = match mode.as_str() {
            "move" => MoveMode::Move,
            "copy" => MoveMode::Copy,
            _ => return Err(error(PROJECT_RECORD_INVALID)),
        };
        Ok(ProjectPending {
            request,
            exchange,
            project,
            origin,
            target,
            mode,
        })
    })
    .collect()
}

/// Records a project move in flight, one for each project. Inputs: the open transaction and the
/// pending. Output: Ok, the code of the first field out of bounds, or
/// `move_project_in_progress` while another is recorded.
pub fn record_project_pending(
    tx: &Transaction<'_>,
    pending: &ProjectPending,
) -> Result<(), StorageError> {
    check_request(&pending.request)?;
    let exchange = sqlite_exchange(pending.exchange).ok_or_else(|| error(EXCHANGE_INVALID))?;
    check_project(&pending.project)?;
    let origin = path_text(&pending.origin, ORIGIN_INVALID)?;
    let target = path_text(&pending.target, TARGET_INVALID)?;
    let mode = match pending.mode {
        MoveMode::Move => "move",
        MoveMode::Copy => "copy",
    };
    let rows = tx
        .execute(
            "INSERT INTO fs_home_project_moves
             (request, exchange, project, origin, target, mode)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
            params![
                pending.request,
                exchange,
                pending.project,
                origin,
                target,
                mode
            ],
        )
        .map_err(error)?;
    if rows == 0 {
        return Err(error("move_project_in_progress"));
    }
    Ok(())
}

/// Says of a move on record that its folder is somewhere else than it was sent. Inputs: the
/// open transaction and the move as it is now, under its exchange. Output: Ok, the code of the
/// first field out of bounds, or `move_project_unknown` when no such move is on record.
pub fn redirect_project_pending(
    tx: &Transaction<'_>,
    pending: &ProjectPending,
) -> Result<(), StorageError> {
    if !clear_project_pending(tx, pending.exchange)? {
        return Err(error("move_project_unknown"));
    }
    record_project_pending(tx, pending)
}

/// Clears the project move of an exchange and the folder on record for it when its exchange asks.
/// Inputs: the open transaction and the exchange. Output: whether a pending was cleared.
pub fn clear_project_pending(tx: &Transaction<'_>, exchange: u64) -> Result<bool, StorageError> {
    let Some(exchange) = sqlite_exchange(exchange) else {
        return Ok(false);
    };
    let rows = tx
        .execute(
            "DELETE FROM fs_home_project_moves WHERE exchange = ?1",
            [exchange],
        )
        .map_err(error)?;
    super::landing::clear(tx, exchange)?;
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

/// Checks a project id by the engine's identity rule. Input: the id. Output: Ok, or
/// `move_project_record_invalid`.
fn check_project(project: &str) -> Result<(), StorageError> {
    kernel_common::names::validate_identity(project).map_err(|_| error(PROJECT_RECORD_INVALID))
}

pub(super) fn sqlite_exchange(exchange: u64) -> Option<i64> {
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
