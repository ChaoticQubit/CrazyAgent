use crate::StorageError;
use crate::state_log::error;
use rusqlite::{Connection, OptionalExtension, params};

#[cfg(test)]
mod tests;

/// The most events one plugin may emit in one clock minute.
pub const EMITS_PER_MINUTE_MAX: u64 = 600;
/// The most events one plugin may emit in any 60 clock minutes.
pub const EMITS_PER_HOUR_MAX: u64 = 20_000;
/// The length of one budget minute.
pub const MINUTE_MS: u64 = 60_000;
/// How many minute rows make the hour.
const HOUR_MINUTES: i64 = 60;

const _: () = assert!(EMITS_PER_MINUTE_MAX < EMITS_PER_HOUR_MAX);
const _: () = assert!(EMITS_PER_MINUTE_MAX * HOUR_MINUTES as u64 > EMITS_PER_HOUR_MAX);

/// Reads one plugin's counts of the current minute and the 59 before it: a primary-key
/// range of at most 60 rows, plus any row a clock that went back left after it.
const READ_SQL: &str = "SELECT COALESCE(SUM(count), 0), \
    COALESCE(SUM(CASE WHEN minute = ?2 THEN count END), 0), \
    COUNT(CASE WHEN minute = ?2 THEN 1 END) \
    FROM plugin_emit_minutes WHERE plugin = ?1 AND minute > ?2 - 60";
/// Adds a count to one plugin's current minute.
const UPSERT_SQL: &str = "INSERT INTO plugin_emit_minutes(plugin, minute, count) \
    VALUES (?1, ?2, ?3) ON CONFLICT(plugin, minute) DO UPDATE SET count = count + excluded.count";
/// Drops one plugin's minute rows that left the hour.
const DELETE_SQL: &str = "DELETE FROM plugin_emit_minutes WHERE plugin = ?1 AND minute <= ?2 - 60";

/// Creates `plugin_emit_minutes` when the store has none: one row per plugin and clock
/// minute that emitted. Input: the connection or open transaction. Output: Ok, or the
/// store's refusal.
pub fn initialize(db: &Connection) -> Result<(), StorageError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS plugin_emit_minutes (
            plugin TEXT NOT NULL CHECK(length(plugin) BETWEEN 1 AND 64),
            minute INTEGER NOT NULL CHECK(minute >= 0),
            count INTEGER NOT NULL CHECK(count BETWEEN 1 AND 600),
            PRIMARY KEY (plugin, minute)
        ) STRICT, WITHOUT ROWID;",
    )
    .map_err(error)
}

/// Counts `count` events of one plugin against its budget, all or none, in the caller's
/// transaction: one read of the last 60 minute rows, then, only when both the minute and
/// the hour still have room for all of them, one write to the current minute, and the
/// rows that left the hour are dropped when that write starts a new minute. A refusal
/// writes nothing. Inputs: the connection, the plugin id, the time and the count, 1 to
/// [`EMITS_PER_MINUTE_MAX`]. Output: whether the events were counted, or
/// `plugin_emit_bounds` or the store's refusal.
pub fn admit(db: &Connection, plugin: &str, at_ms: u64, count: u64) -> Result<bool, StorageError> {
    if count == 0 || count > EMITS_PER_MINUTE_MAX || at_ms > i64::MAX as u64 {
        return Err(error("plugin_emit_bounds"));
    }
    let minute = i64::try_from(at_ms / MINUTE_MS).expect("a minute of an i64 time fits i64");
    let (hour, now, started): (i64, i64, i64) = db
        .prepare_cached(READ_SQL)
        .and_then(|mut statement| {
            statement
                .query_row(params![plugin, minute], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .optional()
        })
        .map_err(error)?
        .unwrap_or((0, 0, 0));
    let (hour, now) = (
        u64::try_from(hour).map_err(error)?,
        u64::try_from(now).map_err(error)?,
    );
    assert!(now <= EMITS_PER_MINUTE_MAX && now <= hour);
    if now + count > EMITS_PER_MINUTE_MAX || hour + count > EMITS_PER_HOUR_MAX {
        return Ok(false);
    }
    let added = i64::try_from(count).expect("a minute's count fits i64");
    let written = db
        .prepare_cached(UPSERT_SQL)
        .and_then(|mut statement| statement.execute(params![plugin, minute, added]))
        .map_err(error)?;
    assert_eq!(written, 1, "one minute row takes the count");
    if started == 0 {
        db.prepare_cached(DELETE_SQL)
            .and_then(|mut statement| statement.execute(params![plugin, minute]))
            .map_err(error)?;
    }
    Ok(true)
}
