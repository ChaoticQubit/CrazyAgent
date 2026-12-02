use crate::StorageError;
use crate::state_log::error;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

#[cfg(test)]
mod tests;

/// The most bytes a plugin id or a stem may hold in a cursor row.
pub const NAME_BYTES_MAX: usize = 64;

/// Reads one subscriber's cursor by its key.
const READ_SQL: &str = "SELECT seq, skipped FROM plugin_cursors WHERE plugin = ?1 AND stem = ?2";
/// Starts a cursor at a seq when the subscriber has none.
const START_SQL: &str = "INSERT INTO plugin_cursors(plugin, stem, seq, skipped) \
    VALUES (?1, ?2, ?3, 0) ON CONFLICT(plugin, stem) DO NOTHING";
/// Moves a cursor forward and adds to its skipped count.
const ADVANCE_SQL: &str = "UPDATE plugin_cursors SET seq = ?3, skipped = skipped + ?4 \
    WHERE plugin = ?1 AND stem = ?2 AND seq < ?3";
/// Drops one subscriber's cursor.
const DROP_SQL: &str = "DELETE FROM plugin_cursors WHERE plugin = ?1 AND stem = ?2";
/// Every cursor, in key order.
const ALL_SQL: &str = "SELECT plugin, stem, seq, skipped FROM plugin_cursors ORDER BY plugin, stem";
/// The log's last seq, 0 for an empty log.
const LAST_SEQ_SQL: &str = "SELECT COALESCE(MAX(seq), 0) FROM state_log";

/// One subscriber's place in the log: the last seq delivered or passed for one stem it
/// subscribes to, and how many records it passed without a delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    pub plugin: String,
    pub stem: String,
    pub seq: u64,
    pub skipped: u64,
}

/// Creates `plugin_cursors` when the store has none. Input: the connection or open
/// transaction. Output: Ok, or the store's refusal.
pub fn initialize(db: &Connection) -> Result<(), StorageError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS plugin_cursors (
            plugin TEXT NOT NULL CHECK(length(plugin) BETWEEN 1 AND 64),
            stem TEXT NOT NULL CHECK(length(stem) BETWEEN 1 AND 64),
            seq INTEGER NOT NULL CHECK(seq >= 0),
            skipped INTEGER NOT NULL DEFAULT 0 CHECK(skipped >= 0),
            PRIMARY KEY (plugin, stem)
        ) STRICT, WITHOUT ROWID;",
    )
    .map_err(error)
}

/// Refuses a plugin id or stem that is empty or longer than [`NAME_BYTES_MAX`]. Inputs:
/// the plugin and the stem. Output: Ok, or `plugin_cursor_bounds`.
fn check_names(plugin: &str, stem: &str) -> Result<(), StorageError> {
    let fits = |name: &str| !name.is_empty() && name.len() <= NAME_BYTES_MAX;
    if !fits(plugin) || !fits(stem) {
        return Err(error("plugin_cursor_bounds"));
    }
    Ok(())
}

/// One subscriber's cursor: one primary-key read. Inputs: the connection, the plugin and
/// the stem. Output: the cursor, none before its start, or the store's refusal.
pub fn read(db: &Connection, plugin: &str, stem: &str) -> Result<Option<Cursor>, StorageError> {
    check_names(plugin, stem)?;
    let row: Option<(i64, i64)> = db
        .prepare_cached(READ_SQL)
        .and_then(|mut statement| {
            statement
                .query_row(params![plugin, stem], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
        })
        .map_err(error)?;
    row.map(|(seq, skipped)| {
        Ok(Cursor {
            plugin: plugin.to_owned(),
            stem: stem.to_owned(),
            seq: u64::try_from(seq).map_err(error)?,
            skipped: u64::try_from(skipped).map_err(error)?,
        })
    })
    .transpose()
}

/// Starts a subscriber's cursor at the log's last seq when it has none, so it gets only
/// events logged after its start; a cursor it has stays. A store with no log yet gets the
/// log table in the same transaction and starts at 0. Inputs: the transaction, the
/// plugin and the stem. Output: the cursor's seq, or the store's refusal.
pub fn start(tx: &Transaction<'_>, plugin: &str, stem: &str) -> Result<u64, StorageError> {
    check_names(plugin, stem)?;
    if let Some(cursor) = read(tx, plugin, stem)? {
        return Ok(cursor.seq);
    }
    crate::state_log::ensure(tx)?;
    let last: i64 = tx
        .prepare_cached(LAST_SEQ_SQL)
        .and_then(|mut statement| statement.query_row([], |row| row.get(0)))
        .map_err(error)?;
    let written = tx
        .prepare_cached(START_SQL)
        .and_then(|mut statement| statement.execute(params![plugin, stem, last]))
        .map_err(error)?;
    assert_eq!(written, 1, "a missing cursor takes one row");
    u64::try_from(last).map_err(error)
}

/// Moves a subscriber's cursor forward to `seq`, adding `skipped` records passed without a
/// delivery. Inputs: the transaction, the plugin, the stem, the new seq and the skipped
/// count. Output: Ok, `plugin_cursor_missing` before a start, `plugin_cursor_backwards`
/// for a seq at or before the cursor, or the store's refusal.
pub fn advance(
    tx: &Transaction<'_>,
    plugin: &str,
    stem: &str,
    seq: u64,
    skipped: u64,
) -> Result<(), StorageError> {
    check_names(plugin, stem)?;
    let Some(cursor) = read(tx, plugin, stem)? else {
        return Err(error("plugin_cursor_missing"));
    };
    if seq <= cursor.seq {
        return Err(error("plugin_cursor_backwards"));
    }
    let seq = i64::try_from(seq).map_err(|_| error("plugin_cursor_bounds"))?;
    let skipped = i64::try_from(skipped).map_err(|_| error("plugin_cursor_bounds"))?;
    let written = tx
        .prepare_cached(ADVANCE_SQL)
        .and_then(|mut statement| statement.execute(params![plugin, stem, seq, skipped]))
        .map_err(error)?;
    assert_eq!(written, 1, "a read cursor moves forward in one row");
    Ok(())
}

/// Drops a subscriber's cursor, so a later start begins at the log's last seq again.
/// Inputs: the transaction, the plugin and the stem. Output: whether a cursor was dropped,
/// or the store's refusal.
pub fn drop_cursor(tx: &Transaction<'_>, plugin: &str, stem: &str) -> Result<bool, StorageError> {
    check_names(plugin, stem)?;
    let dropped = tx
        .prepare_cached(DROP_SQL)
        .and_then(|mut statement| statement.execute(params![plugin, stem]))
        .map_err(error)?;
    assert!(dropped <= 1, "one row per key");
    Ok(dropped == 1)
}

/// Every cursor, in key order: the table holds one row per subscribed (plugin, stem).
/// Input: the connection. Output: the cursors, or the store's refusal.
pub fn all(db: &Connection) -> Result<Vec<Cursor>, StorageError> {
    let mut statement = db.prepare_cached(ALL_SQL).map_err(error)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(error)?;
    let mut cursors = Vec::new();
    for row in rows {
        let (plugin, stem, seq, skipped) = row.map_err(error)?;
        cursors.push(Cursor {
            plugin,
            stem,
            seq: u64::try_from(seq).map_err(error)?,
            skipped: u64::try_from(skipped).map_err(error)?,
        });
    }
    Ok(cursors)
}
