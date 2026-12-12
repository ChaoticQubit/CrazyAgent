use crate::StorageError;
use crate::state_log::{TOMBSTONE, error};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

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

/// The days a plugin event's body is kept before a pass tombstones it, before the owner
/// saves any.
pub const KEEP_DAYS_DEFAULT: u16 = 30;
/// The fewest days the owner may keep plugin events.
pub const KEEP_DAYS_MIN: u16 = 1;
/// The most days the owner may keep plugin events.
pub const KEEP_DAYS_MAX: u16 = 365;
/// The length of one kept day.
pub const DAY_MS: u64 = 86_400_000;
/// The bounds of one pass: the most log rows of any aggregate it walks, a primary-key
/// range read of seq, time, aggregate and kind, never a body, and the most plugin event
/// bodies it tombstones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PruneCaps {
    pub walk: usize,
    pub tombstones: usize,
}

/// The pass an emit runs inside its caller's transaction, once a minute per emitting
/// plugin.
pub const EMIT_PASS: PruneCaps = PruneCaps {
    walk: 4096,
    tombstones: 256,
};
/// The pass the dispatcher runs in its own transaction, up to [`TICK_PASSES_MAX`] a tick.
pub const TICK_PASS: PruneCaps = PruneCaps {
    walk: 16_384,
    tombstones: 4096,
};
/// The most passes one dispatcher tick runs while a cap stopped the pass before.
pub const TICK_PASSES_MAX: usize = 8;

const _: () = assert!(EMIT_PASS.tombstones >= 1 && EMIT_PASS.tombstones <= EMIT_PASS.walk);
const _: () = assert!(TICK_PASS.tombstones >= 1 && TICK_PASS.tombstones <= TICK_PASS.walk);
const _: () = assert!(EMIT_PASS.walk <= TICK_PASS.walk);
const _: () = assert!(
    (TICK_PASS.tombstones * TICK_PASSES_MAX * 60) as u64 > EMITS_PER_HOUR_MAX,
    "one tick a minute drains a plugin at its hour budget"
);

/// What one pass did: the bodies it tombstoned, and whether a cap stopped it, so rows past
/// the window may remain after its watermark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pruned {
    pub tombstoned: u64,
    pub capped: bool,
}
const _: () = assert!(KEEP_DAYS_MIN <= KEEP_DAYS_DEFAULT && KEEP_DAYS_DEFAULT <= KEEP_DAYS_MAX);
const _: () = assert!((KEEP_DAYS_MAX as u64) * DAY_MS < i64::MAX as u64);

/// Saves the owner's keep days in its one row.
pub const KEEP_UPSERT_SQL: &str = "INSERT INTO plugin_events_keep_settings(singleton, days) \
    VALUES (1, ?1) ON CONFLICT(singleton) DO UPDATE SET days = excluded.days";
/// Reads the owner's keep days.
const KEEP_READ_SQL: &str = "SELECT days FROM plugin_events_keep_settings WHERE singleton = 1";
/// Reads the last seq a pass walked past.
const SWEPT_READ_SQL: &str = "SELECT last_seq FROM plugin_events_swept WHERE singleton = 1";
/// Moves the watermark to the last seq a pass walked past and, when the pass tombstoned a
/// body, records that a checkpoint is owed.
const SWEPT_UPSERT_SQL: &str = "INSERT INTO plugin_events_swept(singleton, last_seq, owed) \
    VALUES (1, ?1, ?2) ON CONFLICT(singleton) DO UPDATE SET last_seq = excluded.last_seq, \
    owed = max(owed, excluded.owed)";
/// Reads whether a checkpoint is owed, and the watermark it was owed at.
const OWED_READ_SQL: &str = "SELECT owed, last_seq FROM plugin_events_swept WHERE singleton = 1";
/// Clears the owed checkpoint while the watermark is the one read before the checkpoint: a
/// pass that tombstoned after that read moved the watermark, so its mark stays.
const OWED_CLEAR_SQL: &str =
    "UPDATE plugin_events_swept SET owed = 0 WHERE singleton = 1 AND last_seq = ?1";
/// The log rows after the watermark, in seq order, at most one pass of them.
const WALK_SQL: &str =
    "SELECT seq, at_ms, aggregate, kind FROM state_log WHERE seq > ?1 ORDER BY seq LIMIT ?2";
/// Tombstones the plugin events' bodies of one walked seq range; engine kinds of the
/// plugins aggregate never start with `plugin.`.
const TOMBSTONE_SQL: &str = "UPDATE state_log SET body = ?3 WHERE seq > ?1 AND seq <= ?2 \
    AND aggregate = 'plugins' AND substr(kind, 1, 7) = 'plugin.' AND body <> ?3";

/// What [`admit`] did with a count: refused it, counted it, or counted it as the plugin's
/// first in this minute, the moment a pass runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admitted {
    Refused,
    Counted,
    FirstOfMinute,
}

/// Creates the budget's `plugin_emit_minutes`, the owner's `plugin_events_keep_settings`
/// and the pass's `plugin_events_swept` when the store has none. Input: the connection or
/// open transaction. Output: Ok, or the store's refusal.
pub fn initialize(db: &Connection) -> Result<(), StorageError> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS plugin_emit_minutes (
            plugin TEXT NOT NULL CHECK(length(plugin) BETWEEN 1 AND 64),
            minute INTEGER NOT NULL CHECK(minute >= 0),
            count INTEGER NOT NULL CHECK(count BETWEEN 1 AND 600),
            PRIMARY KEY (plugin, minute)
        ) STRICT, WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS plugin_events_keep_settings (
            singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
            days INTEGER NOT NULL CHECK(days BETWEEN 1 AND 365)
        ) STRICT;
        CREATE TABLE IF NOT EXISTS plugin_events_swept (
            singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
            last_seq INTEGER NOT NULL CHECK(last_seq >= 0),
            owed INTEGER NOT NULL DEFAULT 0 CHECK(owed IN (0, 1))
        ) STRICT;",
    )
    .map_err(error)
}

/// Refuses keep days outside [`KEEP_DAYS_MIN`] to [`KEEP_DAYS_MAX`]. Input: the days.
/// Output: Ok, or `plugin_events_keep_bounds`.
pub fn check_keep_days(days: u16) -> Result<(), StorageError> {
    if !(KEEP_DAYS_MIN..=KEEP_DAYS_MAX).contains(&days) {
        return Err(error("plugin_events_keep_bounds"));
    }
    Ok(())
}

/// The owner's keep days: one primary-key read, [`KEEP_DAYS_DEFAULT`] before any save.
/// Input: the connection. Output: the days, or the store's refusal.
pub fn keep_days(db: &Connection) -> Result<u16, StorageError> {
    let stored: Option<i64> = db
        .prepare_cached(KEEP_READ_SQL)
        .and_then(|mut statement| statement.query_row([], |row| row.get(0)).optional())
        .map_err(error)?;
    let Some(stored) = stored else {
        return Ok(KEEP_DAYS_DEFAULT);
    };
    let days = u16::try_from(stored).map_err(|_| error("plugin_events_keep_bounds"))?;
    check_keep_days(days)?;
    Ok(days)
}

/// One pass over the log, in the caller's transaction: walks at most `caps.walk` rows
/// after the watermark and passes at most `caps.tombstones` plugin events, stops at the
/// first row inside the window or past the subscribers' cursor minimum (none: every
/// subscriber is past), tombstones the bodies of the plugin events it walked past under
/// `secure_delete`, and moves the watermark there. A clock that went back only stops the
/// walk sooner. Inputs: the transaction, the time, the keep days, the cursor minimum and
/// the caps. Output: the tombstoned count and whether a cap stopped the pass, or the
/// store's refusal.
pub fn prune(
    tx: &Transaction<'_>,
    now_ms: u64,
    days: u16,
    cursor: Option<u64>,
    caps: PruneCaps,
) -> Result<Pruned, StorageError> {
    assert!(caps.tombstones >= 1 && caps.tombstones <= caps.walk);
    check_keep_days(days)?;
    let cutoff = now_ms.saturating_sub(u64::from(days) * DAY_MS);
    let swept: i64 = tx
        .prepare_cached(SWEPT_READ_SQL)
        .and_then(|mut statement| statement.query_row([], |row| row.get(0)).optional())
        .map_err(error)?
        .unwrap_or(0);
    let mut stop = swept;
    let mut plugin_rows = 0_usize;
    let mut walked = 0_usize;
    let mut stopped = false;
    let mut full = false;
    let mut statement = tx.prepare_cached(WALK_SQL).map_err(error)?;
    let mut rows = statement
        .query(params![swept, caps.walk as i64])
        .map_err(error)?;
    while let Some(row) = rows.next().map_err(error)? {
        walked += 1;
        assert!(walked <= caps.walk);
        let seq: i64 = row.get(0).map_err(error)?;
        let at_ms: i64 = row.get(1).map_err(error)?;
        let past_cursor =
            cursor.is_some_and(|cursor| u64::try_from(seq).is_ok_and(|seq| seq > cursor));
        if u64::try_from(at_ms).map_or(true, |at_ms| at_ms >= cutoff) || past_cursor {
            stopped = true;
            break;
        }
        let aggregate = row
            .get_ref(2)
            .and_then(|value| Ok(value.as_str()?))
            .map_err(error)?;
        let kind = row
            .get_ref(3)
            .and_then(|value| Ok(value.as_str()?))
            .map_err(error)?;
        if aggregate == "plugins" && kind.starts_with("plugin.") {
            if plugin_rows == caps.tombstones {
                full = true;
                break;
            }
            plugin_rows += 1;
        }
        assert!(seq > stop, "the walk reads seqs in order");
        stop = seq;
    }
    drop(rows);
    drop(statement);
    let capped = full || (!stopped && walked == caps.walk);
    if stop == swept {
        return Ok(Pruned {
            tombstoned: 0,
            capped,
        });
    }
    let pruned = crate::state_log::replay::securely(tx, || {
        tx.prepare_cached(TOMBSTONE_SQL)
            .and_then(|mut statement| statement.execute(params![swept, stop, TOMBSTONE]))
            .map_err(error)
    })?;
    tx.prepare_cached(SWEPT_UPSERT_SQL)
        .and_then(|mut statement| statement.execute(params![stop, i64::from(pruned > 0)]))
        .map_err(error)?;
    let pruned = u64::try_from(pruned).map_err(error)?;
    assert!(pruned <= plugin_rows as u64 && plugin_rows <= caps.tombstones);
    Ok(Pruned {
        tombstoned: pruned,
        capped,
    })
}

/// Whether a pass at this time would move the watermark: the first log row after it is
/// outside the window and not past the floor. One primary-key read of one row and the
/// watermark, no write, so a caller takes the write lock only when a pass has work.
/// Inputs: the connection, the time, the keep days and the floor. Output: the answer, or
/// the store's refusal.
pub fn pending(
    db: &Connection,
    now_ms: u64,
    days: u16,
    floor: Option<u64>,
) -> Result<bool, StorageError> {
    check_keep_days(days)?;
    let cutoff = now_ms.saturating_sub(u64::from(days) * DAY_MS);
    let swept: i64 = db
        .prepare_cached(SWEPT_READ_SQL)
        .and_then(|mut statement| statement.query_row([], |row| row.get(0)).optional())
        .map_err(error)?
        .unwrap_or(0);
    let first: Option<(i64, i64)> = db
        .prepare_cached(WALK_SQL)
        .and_then(|mut statement| {
            statement
                .query_row(params![swept, 1], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
        })
        .map_err(error)?;
    let Some((seq, at_ms)) = first else {
        return Ok(false);
    };
    let old = u64::try_from(at_ms).is_ok_and(|at_ms| at_ms < cutoff);
    let under = floor.is_none_or(|floor| u64::try_from(seq).is_ok_and(|seq| seq <= floor));
    Ok(old && under)
}

/// Counts `count` events of one plugin against its budget, all or none, in the caller's
/// transaction: one read of the last 60 minute rows, then, only when both the minute and
/// the hour still have room for all of them, one write to the current minute, and the
/// rows that left the hour are dropped when that write starts a new minute. A refusal
/// writes nothing. Inputs: the connection, the plugin id, the time and the count, 1 to
/// [`EMITS_PER_MINUTE_MAX`]. Output: whether the events were counted, and whether first in
/// the minute, or `plugin_emit_bounds` or the store's refusal.
pub fn admit(
    db: &Connection,
    plugin: &str,
    at_ms: u64,
    count: u64,
) -> Result<Admitted, StorageError> {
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
        return Ok(Admitted::Refused);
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
        return Ok(Admitted::FirstOfMinute);
    }
    Ok(Admitted::Counted)
}

/// Runs the checkpoint a committed pass owes, outside any transaction: moves every WAL
/// frame into the file and empties the WAL, so no old page image of a tombstoned body
/// stays in it, and only then clears the owed mark, so a crash or a busy checkpoint leaves
/// it owed. A busy checkpoint logs one line and writes nothing. Input: the connection, with
/// no open transaction. Output: true when nothing is owed or the WAL was emptied, false
/// when every try was busy, or the store's refusal.
pub fn settle(db: &Connection) -> Result<bool, StorageError> {
    assert!(db.is_autocommit(), "a checkpoint runs after the commit");
    let owed: Option<(i64, i64)> = db
        .prepare_cached(OWED_READ_SQL)
        .and_then(|mut statement| {
            statement
                .query_row([], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
        })
        .map_err(error)?;
    let Some((1, watermark)) = owed else {
        return Ok(true);
    };
    if !crate::state_log::replay::checkpoint(db) {
        eprintln!("plugin_events_checkpoint_busy");
        return Ok(false);
    }
    let cleared = db
        .prepare_cached(OWED_CLEAR_SQL)
        .and_then(|mut statement| statement.execute([watermark]))
        .map_err(error)?;
    assert!(cleared <= 1, "one watermark row");
    Ok(true)
}
