use copy::Copy;
use kernel_common::names::ENGINE_DATABASE;
use kernel_storage::fs_home::home;
use kernel_storage::{StorageError, namespace, plugin_emits, questions, state_log, subscriptions};
use rusqlite::config::DbConfig;
use rusqlite::{Connection, ErrorCode, OpenFlags, Transaction, TransactionBehavior};
use shape::Shape;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use steps::{Later, STEPS, Step};

mod copy;
mod shape;
mod steps;
#[cfg(test)]
mod tests;
mod words;

pub(crate) use words::words;

/// How long a connection waits for another writer before it reports busy.
const BUSY: Duration = Duration::from_millis(250);

/// How long a new reader waits for a store another connection is closing or recovering.
const READER_WAIT: Duration = Duration::from_secs(2);

/// The refusal of a store that would not open.
const OPEN: &str = "host_store_open";

/// The refusal of a store that will not keep a write-ahead log.
const WAL: &str = "host_store_wal_refused";

/// The refusal of a store whose tables would not be made.
const SCHEMA: &str = "host_store_schema";

/// The refusal of a store whose name is a link to another file.
const LINKED: &str = "host_store_linked";

/// The refusal of a store another program keeps from being read or changed.
const HELD: &str = "host_store_held";

/// The refusal of a store SQLite finds damaged.
const DAMAGED: &str = "host_store_damaged";

/// The refusal of a store a newer build has changed.
const NEWER: &str = "host_store_newer";

/// The refusal of a store no 2.5 build made.
const UNKNOWN: &str = "host_store_unknown";

/// The refusal of an older store that could not be changed to this build's.
const UPGRADE: &str = "host_store_upgrade";

/// The store's tables beside the kernel's own: the `state` revision row and the `events`
/// rows a client's feed replays.
const TABLES: &str = "CREATE TABLE IF NOT EXISTS state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
     INSERT OR IGNORE INTO state VALUES (1, 0);
     CREATE TABLE IF NOT EXISTS events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);";

/// A refusal with a fixed code, so no SQLite text leaves the store. Input: the code. Output:
/// the refusal.
fn refused(code: &str) -> StorageError {
    StorageError(code.to_owned())
}

/// The refusal an SQLite failure stands for: [`HELD`] or [`DAMAGED`] where it says so, else
/// `code`. Input: the code. Output: the conversion.
fn or(code: &'static str) -> impl Fn(rusqlite::Error) -> StorageError {
    move |error| {
        refused(match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => HELD,
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => DAMAGED,
            _ => code,
        })
    }
}

/// Opens the host's store in its state root for writing, with a write-ahead log and full sync.
/// A store that is not there is made with every table and the `state` revision at 0. One an
/// older 2.5 build made is changed to this build's version, all of it or nothing, with every
/// row kept, after a whole copy of it is made in the `backups` folder beside it, and so are the
/// rows an older build wrote into a store already changed. A store this build cannot take is
/// left as it is. Input: the state root. Output: the connection.
///
/// # Errors
///
/// `host_store_newer`, `host_store_unknown`, `host_store_damaged`, `host_store_held`,
/// `host_store_linked`, `host_store_copy` when no copy could be made, `host_store_upgrade` when
/// a change of an older store failed, `host_store_wal_refused` for a store that keeps another
/// journal, `host_store_schema` when a new store's tables cannot be made, or `host_store_open`
/// for any other store that will not open.
pub fn open(state_root: &Path) -> Result<Connection, StorageError> {
    open_by(state_root, STEPS)
}

/// [`open`] with the steps named. Inputs: the state root and the steps. Output: as [`open`].
fn open_by(state_root: &Path, steps: &[Step]) -> Result<Connection, StorageError> {
    let path = state_root.join(ENGINE_DATABASE);
    match std::fs::symlink_metadata(&path) {
        Ok(found) if found.is_symlink() => return Err(refused(LINKED)),
        Ok(found) if !found.is_file() => return Err(refused(OPEN)),
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(refused(OPEN)),
        Ok(_) | Err(_) => {}
    }
    let mut db = Connection::open(&path).map_err(or(OPEN))?;
    match prepare(&mut db, &path, steps) {
        Ok(()) => Ok(db),
        Err(refusal) => {
            leave(db, &path);
            Err(refusal)
        }
    }
}

/// Makes a connection's store ready for this build: its version first, before anything is
/// written, then its journal, and a read through that journal, which makes the files a
/// [`reader`] needs. Inputs: the connection, the store's path and the steps. Output: Ok, or
/// the refusal of [`open`].
fn prepare(db: &mut Connection, path: &Path, steps: &[Step]) -> Result<(), StorageError> {
    let newest = steps::newest(steps);
    db.busy_timeout(BUSY).map_err(or(OPEN))?;
    let found = version(db)?;
    if found > newest {
        return Err(refused(NEWER));
    }
    if found < newest || steps::is_owed(db).map_err(or(OPEN))? {
        if found == 0 && Shape::of(db).map_err(or(OPEN))?.is_empty() {
            keep_log(db)?;
        }
        bring(db, path, steps, newest)?;
    }
    keep_log(db)?;
    if version(db)? != newest {
        return Err(refused(UNKNOWN));
    }
    db.execute_batch("PRAGMA synchronous=FULL;")
        .map_err(or(OPEN))
}

/// Closes a store that was refused, and keeps the changes its write-ahead log still holds
/// where they are instead of moving them into the store. Inputs: the connection and the
/// store's path.
fn leave(db: Connection, path: &Path) {
    let mut log = OsString::from(path);
    log.push("-wal");
    if std::fs::metadata(PathBuf::from(log)).is_ok_and(|log| log.len() > 0) {
        let _ = db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true);
    }
}

/// The version a store says it is at, 0 for one with no number. Input: the store. Output: the
/// version, or the refusal.
fn version(db: &Connection) -> Result<i64, StorageError> {
    let found = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(or(OPEN))?;
    if found < 0 {
        return Err(refused(UNKNOWN));
    }
    Ok(found)
}

/// Turns the write-ahead log on. Input: the store. Output: Ok, or the refusal.
fn keep_log(db: &Connection) -> Result<(), StorageError> {
    let mode: String = db
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .map_err(or(WAL))?;
    if mode != "wal" {
        return Err(refused(WAL));
    }
    Ok(())
}

/// Makes every table and index this build keeps in a store that lacks it. Input: the store or
/// its open transaction. Output: Ok, or the refusal of the first that cannot be made.
fn make_tables(db: &Connection) -> Result<(), StorageError> {
    db.execute_batch(TABLES).map_err(or(SCHEMA))?;
    let kernels = [
        state_log::ensure,
        namespace::initialize,
        plugin_emits::initialize,
        questions::initialize,
        subscriptions::initialize,
        home::initialize,
        crate::model_rows::initialize,
    ];
    for initialize in kernels {
        initialize(db).map_err(|_| refused(SCHEMA))?;
    }
    kernel_plugin_host::store::initialize(db).map_err(|_| refused(SCHEMA))
}

/// The shape of a store this build makes new. Output: the shape, or the refusal.
fn new_shape() -> Result<Shape, StorageError> {
    let db = Connection::open_in_memory().map_err(or(SCHEMA))?;
    make_tables(&db)?;
    Shape::of(&db).map_err(or(SCHEMA))
}

/// Makes an empty store's tables, or copies an older store, runs every step it has not had and
/// carries what an older build wrote into its old tables, in one transaction with the version
/// it reaches, so a stop at any moment leaves the store as
/// it was or at that version. The write lock is held from before the version is read again to
/// the end, so of two hosts one does it and the other finds it done, and nothing is written
/// between the copy and the first step. Inputs: the connection, the store's path, the steps
/// and the version they reach. Output: Ok, or the refusal, with nothing changed.
///
/// # Panics
///
/// When a step ends the transaction it runs in; the copy then stays.
fn bring(
    db: &mut Connection,
    path: &Path,
    steps: &[Step],
    newest: i64,
) -> Result<(), StorageError> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(or(OPEN))?;
    let from = version(&tx)?;
    if from > newest {
        return Err(refused(NEWER));
    }
    let owed = from >= 1 && steps::is_owed(&tx).map_err(or(OPEN))?;
    if from == newest && !owed {
        return Ok(());
    }
    let found = Shape::of(&tx).map_err(or(OPEN))?;
    if from == 0 && found.is_empty() {
        make_tables(&tx)?;
        number(&tx, newest)?;
        return tx.commit().map_err(or(SCHEMA));
    }
    if from == 0 && !steps::is_unnumbered(&found).map_err(or(OPEN))? {
        return Err(refused(UNKNOWN));
    }
    let mut copy = Copy::take(path)?;
    for step in steps.iter().filter(|step| step.to > from) {
        let ran = (step.run)(&tx);
        if tx.is_autocommit() && ran.is_ok() {
            let named = copy.name(from);
            copy.keep();
            panic!("a step ended the transaction it ran in; its copy: {named:?}");
        }
        ran.map_err(or(UPGRADE))?;
    }
    if owed {
        steps::carry(&tx, Later::Old).map_err(or(UPGRADE))?;
    }
    let reached = Shape::of(&tx).map_err(or(UPGRADE))?;
    if !reached.holds(&new_shape()?) {
        return Err(refused(UNKNOWN));
    }
    number(&tx, newest)?;
    copy.name(from)?;
    if let Err(error) = tx.commit() {
        if error.sqlite_error_code() != Some(ErrorCode::DiskFull) {
            copy.keep();
        }
        return Err(or(UPGRADE)(error));
    }
    copy.keep();
    Ok(())
}

/// Says which version a store is at. Inputs: the open transaction and the version.
fn number(tx: &Transaction<'_>, version: i64) -> Result<(), StorageError> {
    tx.pragma_update(None, "user_version", version)
        .map_err(or(UPGRADE))
}

/// Opens the host's store for reading only, so no request a client makes can write to it. The
/// store must exist: [`open`] made it. A change of an older store is one transaction, so a
/// reader sees the store before it or after it. The last connection to close holds the store to
/// itself while it moves its log into it, so a new reader makes its first read here, for up to
/// [`READER_WAIT`]; from then on no close takes the store from it. Input: the state root.
/// Output: the connection.
///
/// # Errors
///
/// `host_store_held`, `host_store_damaged`, or `host_store_open` when the store is missing or
/// will not open otherwise.
pub fn reader(state_root: &Path) -> Result<Connection, StorageError> {
    let db = Connection::open_with_flags(
        state_root.join(ENGINE_DATABASE),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(unread)?;
    db.busy_timeout(READER_WAIT).map_err(unread)?;
    db.query_row("PRAGMA user_version", [], |_| Ok(()))
        .map_err(unread)?;
    db.busy_timeout(BUSY).map_err(unread)?;
    Ok(db)
}

/// Writes why a reader did not open to the host log, as SQLite's extended result code alone.
/// Input: the failure. Output: the refusal it stands for.
fn unread(error: rusqlite::Error) -> StorageError {
    eprintln!("host_store_read_failed sqlite={}", sqlite_code(&error));
    or(OPEN)(error)
}

/// SQLite's extended result code of a failure, 0 for one that is not SQLite's. Input: the
/// failure. Output: the code.
pub(crate) fn sqlite_code(error: &rusqlite::Error) -> i32 {
    error.sqlite_error().map_or(0, |found| found.extended_code)
}
