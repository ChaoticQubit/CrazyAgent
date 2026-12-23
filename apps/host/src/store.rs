use kernel_common::names::ENGINE_DATABASE;
use kernel_storage::fs_home::home;
use kernel_storage::{StorageError, namespace, plugin_emits, questions, subscriptions};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;
use std::time::Duration;

#[cfg(test)]
mod tests;

/// How long a connection waits for another writer before it reports busy.
const BUSY: Duration = Duration::from_millis(250);

/// The refusal of a store that would not open.
const OPEN: &str = "host_store_open";

/// The refusal of a store that will not keep a write-ahead log.
const WAL: &str = "host_store_wal_refused";

/// The refusal of a store whose tables would not be made.
const SCHEMA: &str = "host_store_schema";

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

/// Opens the host's store in its state root for writing and makes every table it needs when
/// it has none: a write-ahead log with full sync, the `state` revision at 0, `events`, and the
/// kernel's namespace, plugin emit and subscription tables, and the plugin host's switch,
/// trust and secret-binding tables, where a bundled plugin with no switch row is on. A store that already holds them
/// is left as it is. Input: the state root. Output: the connection.
///
/// # Errors
///
/// `host_store_open`, `host_store_wal_refused` for a store that keeps another journal, or
/// `host_store_schema` or the kernel's refusal when a table cannot be made.
pub fn open(state_root: &Path) -> Result<Connection, StorageError> {
    let db = Connection::open(state_root.join(ENGINE_DATABASE)).map_err(|_| refused(OPEN))?;
    db.busy_timeout(BUSY).map_err(|_| refused(OPEN))?;
    let mode: String = db
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .map_err(|_| refused(WAL))?;
    if mode != "wal" {
        return Err(refused(WAL));
    }
    db.execute_batch("PRAGMA synchronous=FULL;")
        .map_err(|_| refused(SCHEMA))?;
    db.execute_batch(TABLES).map_err(|_| refused(SCHEMA))?;
    namespace::initialize(&db)?;
    plugin_emits::initialize(&db)?;
    questions::initialize(&db)?;
    subscriptions::initialize(&db)?;
    home::initialize(&db)?;
    crate::model_rows::initialize(&db)?;
    kernel_plugin_host::store::initialize(&db).map_err(|_| refused(SCHEMA))?;
    Ok(db)
}

/// Opens the host's store for reading only, so no request a client makes can write to it. The
/// store must exist: [`open`] made it. Input: the state root. Output: the connection.
///
/// # Errors
///
/// `host_store_open` when the store is missing or will not open.
pub fn reader(state_root: &Path) -> Result<Connection, StorageError> {
    let db = Connection::open_with_flags(
        state_root.join(ENGINE_DATABASE),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| refused(OPEN))?;
    db.busy_timeout(BUSY).map_err(|_| refused(OPEN))?;
    Ok(db)
}
