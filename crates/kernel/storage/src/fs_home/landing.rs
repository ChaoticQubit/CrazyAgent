//! What tells the folder a project move put down from any other folder of its name, and how
//! the last move that went on by itself ended.

use super::home::{MoveMode, ProjectPending, sqlite_exchange};
use super::refused;
use crate::StorageError;
use rusqlite::{Connection, OptionalExtension, params};

/// A folder as the disk knows it, whatever its name: its device and inode, and when it was
/// made where the disk keeps that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderMark {
    pub device: u64,
    pub inode: u64,
    pub made_ns: Option<u64>,
}

impl FolderMark {
    /// The mark of the real folder at a path. Input: the path. Output: it, none for a link,
    /// anything but a folder, or nothing.
    #[cfg(unix)]
    pub fn of(path: &std::path::Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let found = std::fs::symlink_metadata(path).ok()?;
        found.is_dir().then(|| Self {
            device: found.dev(),
            inode: found.ino(),
            made_ns: found
                .created()
                .ok()
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|since| u64::try_from(since.as_nanos()).ok()),
        })
    }

    /// None: project moves run on Unix only.
    #[cfg(not(unix))]
    pub fn of(_: &std::path::Path) -> Option<Self> {
        None
    }

    /// Whether two marks are of one folder. A disk may get another device number when the
    /// system starts again, so the time the folder was made stands in for it. Input: the
    /// other mark. Output: the answer.
    pub fn same(&self, other: &Self) -> bool {
        let made = self.made_ns.is_some() && self.made_ns == other.made_ns;
        self.inode == other.inode && (self.device == other.device || made)
    }
}

/// How a project move that went on by itself ended: the code of why it did not, none when it
/// did, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveEnd {
    pub project: String,
    pub code: Option<String>,
    pub at_ms: u64,
}

pub(super) fn initialize(db: &Connection) -> Result<(), StorageError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS fs_home_project_move_marks (
             exchange INTEGER PRIMARY KEY CHECK (exchange > 0),
             device INTEGER NOT NULL,
             inode INTEGER NOT NULL,
             made_ns INTEGER
         );
         CREATE TABLE IF NOT EXISTS fs_home_project_end (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
             project TEXT NOT NULL CHECK (length(CAST(project AS BLOB)) BETWEEN 1 AND 128),
             code TEXT CHECK (length(code) BETWEEN 1 AND 64),
             at_ms INTEGER NOT NULL
         );",
    )
    .map_err(unread)
}

fn unread(_: rusqlite::Error) -> StorageError {
    refused("home_landing_unreadable")
}

/// Puts on record which folder a project move is about to give its target name. Inputs: the
/// store, the move's exchange and the folder's mark.
///
/// # Errors
///
/// `home_landing_unreadable`.
pub fn record(db: &Connection, exchange: u64, mark: &FolderMark) -> Result<(), StorageError> {
    let exchange =
        sqlite_exchange(exchange).ok_or_else(|| refused("home_move_exchange_invalid"))?;
    db.execute(
        "INSERT INTO fs_home_project_move_marks (exchange, device, inode, made_ns)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (exchange) DO UPDATE SET
             device = excluded.device, inode = excluded.inode, made_ns = excluded.made_ns",
        params![
            exchange,
            mark.device.cast_signed(),
            mark.inode.cast_signed(),
            mark.made_ns.map(u64::cast_signed)
        ],
    )
    .map(drop)
    .map_err(unread)
}

/// The folder on record for a project move. Inputs: the store and the move's exchange.
/// Output: its mark, none when the move never came to give a folder its name.
///
/// # Errors
///
/// `home_landing_unreadable`.
pub fn recorded(db: &Connection, exchange: u64) -> Result<Option<FolderMark>, StorageError> {
    let Some(exchange) = sqlite_exchange(exchange) else {
        return Ok(None);
    };
    db.query_row(
        "SELECT device, inode, made_ns FROM fs_home_project_move_marks WHERE exchange = ?1",
        [exchange],
        |row| {
            Ok(FolderMark {
                device: row.get::<_, i64>(0)?.cast_unsigned(),
                inode: row.get::<_, i64>(1)?.cast_unsigned(),
                made_ns: row.get::<_, Option<i64>>(2)?.map(i64::cast_unsigned),
            })
        },
    )
    .optional()
    .map_err(unread)
}

/// Whether the folder of a project move is at its target: the very folder on record for it,
/// so one of the same name that somebody else made is not it. Inputs: the store and the move.
///
/// # Errors
///
/// `home_landing_unreadable`.
pub fn landed(db: &Connection, pending: &ProjectPending) -> Result<bool, StorageError> {
    let ours = recorded(db, pending.exchange)?;
    let there = FolderMark::of(&pending.target);
    Ok(ours
        .zip(there)
        .is_some_and(|(ours, there)| ours.same(&there)))
}

/// Whether the folder of a rename on record is at neither of its places, as when its disk
/// is not connected: nothing says yet whether it was renamed. Inputs: the store and the move.
///
/// # Errors
///
/// `home_landing_unreadable`.
pub fn unseen(db: &Connection, pending: &ProjectPending) -> Result<bool, StorageError> {
    if pending.mode != MoveMode::Move {
        return Ok(false);
    }
    let Some(ours) = recorded(db, pending.exchange)? else {
        return Ok(false);
    };
    let holds = |path| FolderMark::of(path).is_some_and(|found| ours.same(&found));
    Ok(!holds(&pending.target) && !holds(&pending.origin))
}

pub(super) fn clear(db: &Connection, exchange: i64) -> Result<(), StorageError> {
    db.execute(
        "DELETE FROM fs_home_project_move_marks WHERE exchange = ?1",
        [exchange],
    )
    .map(drop)
    .map_err(unread)
}

/// Keeps how a project move that went on by itself ended, in place of the one before.
/// Inputs: the store and the end.
///
/// # Errors
///
/// `home_landing_unreadable`.
pub fn keep_end(db: &Connection, end: &MoveEnd) -> Result<(), StorageError> {
    db.execute(
        "INSERT INTO fs_home_project_end (singleton, project, code, at_ms) VALUES (1, ?1, ?2, ?3)
         ON CONFLICT (singleton) DO UPDATE SET project = excluded.project,
             code = excluded.code, at_ms = excluded.at_ms",
        params![end.project, end.code, end.at_ms.cast_signed()],
    )
    .map(drop)
    .map_err(unread)
}

/// How the last project move that went on by itself ended. Input: the store. Output: it, or
/// none.
///
/// # Errors
///
/// `home_landing_unreadable`.
pub fn end(db: &Connection) -> Result<Option<MoveEnd>, StorageError> {
    db.query_row(
        "SELECT project, code, at_ms FROM fs_home_project_end WHERE singleton = 1",
        [],
        |row| {
            Ok(MoveEnd {
                project: row.get(0)?,
                code: row.get(1)?,
                at_ms: row.get::<_, i64>(2)?.cast_unsigned(),
            })
        },
    )
    .optional()
    .map_err(unread)
}

/// Forgets how the last project move ended, as when another begins. Input: the store.
///
/// # Errors
///
/// `home_landing_unreadable`.
pub fn forget_end(db: &Connection) -> Result<(), StorageError> {
    db.execute("DELETE FROM fs_home_project_end", [])
        .map(drop)
        .map_err(unread)
}

#[cfg(test)]
mod tests;
