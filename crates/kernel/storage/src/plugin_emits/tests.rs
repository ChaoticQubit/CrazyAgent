use super::*;
use crate::state_log::{AggregateName, Appender, Draft, FenceCheck, TOMBSTONE};
use rusqlite::Connection;

/// A store holding the budget, keep and watermark tables, the `state` row at revision 0
/// and the `events` table. Output: the connection.
fn store() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
        CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);
        INSERT INTO state VALUES (1,0);",
    )
    .unwrap();
    initialize(&db).unwrap();
    db
}

/// Counts a plugin's events as `admit` does and reads the answer as counted or refused.
/// Inputs: as [`admit`]. Output: whether the events were counted.
fn counts(db: &Connection, plugin: &str, at_ms: u64, count: u64) -> Result<bool, StorageError> {
    admit(db, plugin, at_ms, count).map(|admitted| admitted != Admitted::Refused)
}

/// Every budget row as plugin, minute and count, in key order. Input: the connection.
/// Output: the rows.
fn rows(db: &Connection) -> Vec<(String, i64, i64)> {
    db.prepare("SELECT plugin, minute, count FROM plugin_emit_minutes ORDER BY plugin, minute")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The time at the start of a clock minute. Input: the minute. Output: its first ms.
fn at(minute: u64) -> u64 {
    minute * MINUTE_MS
}

#[test]
fn the_minute_cap_passes_600_and_refuses_601_with_no_append() {
    let db = store();
    assert_eq!(counts(&db, "note-p", at(10), 599), Ok(true));
    assert_eq!(counts(&db, "note-p", at(10) + 59_999, 1), Ok(true));
    let full = rows(&db);
    assert_eq!(full, [("note-p".to_owned(), 10, 600)]);
    assert_eq!(counts(&db, "note-p", at(10) + 1, 1), Ok(false));
    assert_eq!(rows(&db), full);
    assert_eq!(counts(&db, "other-p", at(10), 1), Ok(true));
    assert_eq!(counts(&db, "note-p", at(11), 1), Ok(true));
}

#[test]
fn the_hour_cap_passes_20000_over_60_minutes_and_refuses_20001_with_no_append() {
    let db = store();
    for minute in 0..34 {
        assert_eq!(counts(&db, "note-p", at(minute), 588), Ok(true));
    }
    assert_eq!(counts(&db, "note-p", at(34), 8), Ok(true));
    assert_eq!(counts(&db, "note-p", at(59), 1), Ok(false));
    let held = rows(&db);
    assert_eq!(held.iter().map(|row| row.2).sum::<i64>(), 20_000);
    assert_eq!(counts(&db, "note-p", at(59), 1), Ok(false));
    assert_eq!(rows(&db), held);
    assert_eq!(counts(&db, "note-p", at(60), 1), Ok(true));
}

#[test]
fn a_batch_one_over_the_minute_or_hour_budget_appends_none() {
    let db = store();
    assert_eq!(counts(&db, "note-p", at(1), 500), Ok(true));
    assert_eq!(counts(&db, "note-p", at(1), 101), Ok(false));
    assert_eq!(counts(&db, "note-p", at(1), 100), Ok(true));
    assert_eq!(rows(&db), [("note-p".to_owned(), 1, 600)]);
}

#[test]
fn minute_rows_older_than_60_minutes_drop_out_of_the_hour_and_are_deleted() {
    let db = store();
    assert_eq!(counts(&db, "note-p", at(100), 600), Ok(true));
    assert_eq!(counts(&db, "note-p", at(101), 600), Ok(true));
    assert_eq!(counts(&db, "other-p", at(100), 5), Ok(true));
    assert_eq!(counts(&db, "note-p", at(160), 1), Ok(true));
    assert_eq!(
        rows(&db),
        [
            ("note-p".to_owned(), 101, 600),
            ("note-p".to_owned(), 160, 1),
            ("other-p".to_owned(), 100, 5),
        ]
    );
    assert_eq!(counts(&db, "note-p", at(161), 1), Ok(true));
    assert_eq!(
        rows(&db),
        [
            ("note-p".to_owned(), 160, 1),
            ("note-p".to_owned(), 161, 1),
            ("other-p".to_owned(), 100, 5),
        ]
    );
}

#[test]
fn a_count_outside_1_to_the_batch_cap_or_a_time_past_i64_is_refused() {
    let db = store();
    let bounds = Err(StorageError("plugin_emit_bounds".into()));
    assert_eq!(counts(&db, "note-p", at(1), 0), bounds);
    assert_eq!(
        counts(&db, "note-p", at(1), EMITS_PER_MINUTE_MAX + 1),
        bounds
    );
    assert_eq!(counts(&db, "note-p", i64::MAX as u64 + 1, 1), bounds);
    assert!(rows(&db).is_empty());
}

#[test]
fn the_budget_read_and_write_use_the_primary_key() {
    let db = store();
    for sql in [READ_SQL, UPSERT_SQL, DELETE_SQL] {
        let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let values: [rusqlite::types::Value; 3] = ["note-p".to_owned().into(), 10.into(), 1.into()];
        let bound = values.iter().take(statement.parameter_count());
        let plan: Vec<String> = statement
            .query_map(rusqlite::params_from_iter(bound), |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            plan.iter().all(|step| !step.starts_with("SCAN")),
            "{sql}: {plan:?}"
        );
    }
}

#[test]
fn the_first_count_of_a_minute_is_marked_first_and_the_next_is_not() {
    let db = store();
    assert_eq!(admit(&db, "note-p", at(5), 1), Ok(Admitted::FirstOfMinute));
    assert_eq!(admit(&db, "note-p", at(5) + 1, 1), Ok(Admitted::Counted));
    assert_eq!(admit(&db, "other-p", at(5), 1), Ok(Admitted::FirstOfMinute));
    assert_eq!(admit(&db, "note-p", at(6), 1), Ok(Admitted::FirstOfMinute));
}

/// The names the pass rows log: the plugins aggregate and one engine aggregate.
fn known(name: &str) -> Option<AggregateName> {
    ["plugins", "ide"]
        .into_iter()
        .find(|known| *known == name)
        .map(AggregateName::new)
}

/// A fence that passes every check. Output: the hook.
fn passing() -> FenceCheck {
    Box::new(|_| Ok(()))
}

/// One logged event the pass rows write: a plugin event of `note-p`, or an engine event of
/// the plugins or ide aggregate.
#[derive(Clone, Copy)]
enum Row {
    Plugin(u64),
    EnginePlugins(u64),
    Ide(u64),
}

/// The body every row the pass rows write carries.
const BODY: &[u8] = b"{\"secret\":\"plugin bytes\"}";

/// Appends rows in one own transaction, each at its own time. Inputs: the store and the
/// rows. Output: none.
fn logged(db: &mut Connection, rows: &[Row]) {
    let tx = db.transaction().unwrap();
    let mut log =
        Appender::own(&tx, passing(), known, |revision| Ok(format!("r{revision}"))).unwrap();
    for row in rows {
        let (aggregate, kind, at_ms) = match *row {
            Row::Plugin(at_ms) => ("plugins", "NoteWritten", at_ms),
            Row::EnginePlugins(at_ms) => ("plugins", "RecordPut", at_ms),
            Row::Ide(at_ms) => ("ide", "Tick", at_ms),
        };
        let draft = Draft {
            aggregate: AggregateName::new(aggregate),
            kind,
            schema: 1,
            at_ms,
            body: BODY,
        };
        match row {
            Row::Plugin(_) => log.append_plugin("note-p", &draft).unwrap(),
            _ => log.append(&draft).unwrap(),
        };
    }
    drop(log);
    tx.commit().unwrap();
}

/// Every log row as seq and whether its body is the tombstone. Input: the store. Output:
/// the rows.
fn tombstoned(db: &Connection) -> Vec<(i64, bool)> {
    db.prepare("SELECT seq, body FROM state_log ORDER BY seq")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get::<_, Vec<u8>>(1)? == TOMBSTONE))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Runs one emit pass in its own committed transaction. Inputs: the store, the time, the
/// days and the cursor minimum. Output: the tombstoned count.
fn pass(db: &mut Connection, now_ms: u64, days: u16, cursor: Option<u64>) -> u64 {
    pass_with(db, now_ms, days, cursor, EMIT_PASS).tombstoned
}

/// Runs one pass with the given caps in its own committed transaction. Inputs: the store,
/// the time, the days, the cursor minimum and the caps. Output: what the pass did.
fn pass_with(
    db: &mut Connection,
    now_ms: u64,
    days: u16,
    cursor: Option<u64>,
    caps: PruneCaps,
) -> Pruned {
    let tx = db.transaction().unwrap();
    let pruned = prune(&tx, now_ms, days, cursor, caps).unwrap();
    tx.commit().unwrap();
    pruned
}

/// The first ms of a day. Input: the day. Output: the time.
fn day(day: u64) -> u64 {
    day * DAY_MS
}

#[test]
fn a_plugin_kind_older_than_the_window_with_every_cursor_past_is_compacted() {
    for cursor in [None, Some(100)] {
        let mut db = store();
        logged(
            &mut db,
            &[Row::Plugin(day(1)), Row::Ide(day(1)), Row::Plugin(day(2))],
        );
        assert_eq!(pass(&mut db, day(40), 30, cursor), 2, "{cursor:?}");
        assert_eq!(
            tombstoned(&db),
            [(1, true), (2, false), (3, true)],
            "{cursor:?}"
        );
    }
}

#[test]
fn a_plugin_kind_a_cursor_has_not_reached_is_kept() {
    let mut db = store();
    logged(
        &mut db,
        &[
            Row::Plugin(day(1)),
            Row::Plugin(day(1)),
            Row::Plugin(day(1)),
        ],
    );
    assert_eq!(pass(&mut db, day(40), 30, Some(1)), 1);
    assert_eq!(tombstoned(&db), [(1, true), (2, false), (3, false)]);
    assert_eq!(pass(&mut db, day(40), 30, Some(3)), 2);
    assert_eq!(tombstoned(&db), [(1, true), (2, true), (3, true)]);
}

#[test]
fn a_plugin_kind_inside_the_window_is_kept() {
    let mut db = store();
    logged(&mut db, &[Row::Plugin(day(9)), Row::Plugin(day(11))]);
    assert_eq!(pass(&mut db, day(40), 30, None), 1);
    assert_eq!(tombstoned(&db), [(1, true), (2, false)]);
    assert_eq!(pass(&mut db, day(40), 1, None), 1);
    assert_eq!(tombstoned(&db), [(1, true), (2, true)]);
}

#[test]
fn a_late_clock_keeps_more_and_never_drops_inside_the_window() {
    let mut db = store();
    logged(
        &mut db,
        &[
            Row::Plugin(day(1)),
            Row::Plugin(day(35)),
            Row::Plugin(day(2)),
        ],
    );
    assert_eq!(pass(&mut db, day(40), 30, None), 1);
    assert_eq!(tombstoned(&db), [(1, true), (2, false), (3, false)]);
}

#[test]
fn engine_plugins_kinds_keep_todays_rule() {
    let mut db = store();
    logged(
        &mut db,
        &[
            Row::EnginePlugins(day(1)),
            Row::Ide(day(1)),
            Row::Plugin(day(1)),
        ],
    );
    assert_eq!(pass(&mut db, day(400), 1, None), 1);
    assert_eq!(tombstoned(&db), [(1, false), (2, false), (3, true)]);
}

#[test]
fn one_pass_walks_at_most_4096_tombstones_at_most_256_and_the_next_pass_continues_from_the_watermark()
 {
    let mut db = store();
    let mut rows = vec![Row::Ide(day(1)); EMIT_PASS.walk - 2];
    rows.extend([Row::Plugin(day(1)); 3]);
    logged(&mut db, &rows);
    assert_eq!(pass(&mut db, day(40), 30, None), 2);
    assert_eq!(swept(&db), EMIT_PASS.walk as i64);
    assert_eq!(pass(&mut db, day(40), 30, None), 1);
    assert!(
        tombstoned(&db)
            .iter()
            .filter(|row| row.0 > EMIT_PASS.walk as i64 - 2)
            .all(|row| row.1)
    );

    let mut db = store();
    logged(
        &mut db,
        &vec![Row::Plugin(day(1)); EMIT_PASS.tombstones + 4],
    );
    assert_eq!(
        pass(&mut db, day(40), 30, None),
        EMIT_PASS.tombstones as u64
    );
    assert_eq!(swept(&db), EMIT_PASS.tombstones as i64);
    assert_eq!(pass(&mut db, day(40), 30, None), 4);
    assert!(tombstoned(&db).iter().all(|row| row.1));
    assert_eq!(pass(&mut db, day(40), 30, None), 0);
}

/// The watermark's last walked seq. Input: the store. Output: the seq.
fn swept(db: &Connection) -> i64 {
    db.query_row(SWEPT_READ_SQL, [], |row| row.get(0)).unwrap()
}

/// A pruned body leaves no readable copy: the row reads as the tombstone, and the store's
/// file pages, read raw after a checkpoint, hold the body's bytes nowhere, since the pass
/// runs under `secure_delete`, which zeroes the old cells and freed pages.
#[test]
fn a_pruned_body_is_unreadable_in_the_row_and_in_the_file() {
    let folder = std::env::temp_dir().join(format!(
        "plugin-prune-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("t")
            .replace("::", "-")
    ));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("engine.db");
    let mut db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
        CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);
        INSERT INTO state VALUES (1,0);",
    )
    .unwrap();
    initialize(&db).unwrap();
    logged(&mut db, &[Row::Plugin(day(1)), Row::Plugin(day(1))]);
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    let needle = b"plugin bytes";
    let holds = |bytes: &[u8]| bytes.windows(needle.len()).any(|window| window == needle);
    assert!(
        holds(&std::fs::read(&path).unwrap()),
        "the body is on disk before"
    );

    assert_eq!(pass(&mut db, day(40), 30, None), 2);
    db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();

    assert!(tombstoned(&db).iter().all(|row| row.1));
    assert!(
        !holds(&std::fs::read(&path).unwrap()),
        "no copy in the main file"
    );
    let wal = folder.join("engine.db-wal");
    if let Ok(bytes) = std::fs::read(&wal) {
        assert!(!holds(&bytes), "no copy in the WAL");
    }
    drop(db);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_keep_days_default_is_30_and_a_saved_value_is_used() {
    let db = store();
    assert_eq!(keep_days(&db), Ok(KEEP_DAYS_DEFAULT));
    assert_eq!(KEEP_DAYS_DEFAULT, 30);
    db.execute(KEEP_UPSERT_SQL, [7]).unwrap();
    assert_eq!(keep_days(&db), Ok(7));
}

#[test]
fn a_keep_days_outside_1_to_365_is_refused_plugin_events_keep_bounds() {
    let bounds = Err(StorageError("plugin_events_keep_bounds".into()));
    assert_eq!(check_keep_days(0), bounds);
    assert_eq!(check_keep_days(366), bounds);
    assert_eq!(check_keep_days(1), Ok(()));
    assert_eq!(check_keep_days(365), Ok(()));
    let db = store();
    assert!(db.execute(KEEP_UPSERT_SQL, [366]).is_err());
    assert!(db.execute(KEEP_UPSERT_SQL, [0]).is_err());
}

#[test]
fn the_pass_reads_and_writes_by_primary_key() {
    let mut db = store();
    logged(&mut db, &[Row::Plugin(day(1))]);
    for sql in [
        WALK_SQL,
        TOMBSTONE_SQL,
        KEEP_READ_SQL,
        SWEPT_READ_SQL,
        SWEPT_UPSERT_SQL,
        OWED_READ_SQL,
        OWED_CLEAR_SQL,
    ] {
        let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let values: [rusqlite::types::Value; 3] = [0.into(), 10.into(), 1.into()];
        let bound = values.iter().take(statement.parameter_count());
        let plan: Vec<String> = statement
            .query_map(rusqlite::params_from_iter(bound), |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            plan.iter().all(|step| !step.starts_with("SCAN")),
            "{sql}: {plan:?}"
        );
    }
}

/// A WAL-mode file store in its own temp folder, with no busy wait so a held reader makes
/// a checkpoint busy at once. Input: the row's name. Output: the folder and the connection.
fn file_store(name: &str) -> (std::path::PathBuf, Connection) {
    let folder = std::env::temp_dir().join(format!("plugin-settle-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let db = Connection::open(folder.join("engine.db")).unwrap();
    db.busy_timeout(std::time::Duration::ZERO).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL;
        CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
        CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);
        INSERT INTO state VALUES (1,0);",
    )
    .unwrap();
    initialize(&db).unwrap();
    (folder, db)
}

/// The WAL's length and whether it holds the body's bytes. Input: the folder. Output: both.
fn wal(folder: &std::path::Path) -> (u64, bool) {
    let path = folder.join("engine.db-wal");
    let bytes = std::fs::read(&path).unwrap_or_else(|failed| panic!("read {path:?}: {failed}"));
    let needle = b"plugin bytes";
    let holds = bytes.windows(needle.len()).any(|window| window == needle);
    (bytes.len() as u64, holds)
}

/// Whether a checkpoint is owed, none before the first pass. Input: the store. Output:
/// the mark.
fn owed(db: &Connection) -> Option<i64> {
    db.query_row(OWED_READ_SQL, [], |row| row.get(0))
        .optional()
        .unwrap()
}

#[test]
fn a_pass_that_pruned_checkpoints_after_commit_and_the_wal_holds_no_body_bytes() {
    let (folder, mut db) = file_store("pruned");
    logged(&mut db, &[Row::Plugin(day(1)), Row::Plugin(day(1))]);
    assert!(wal(&folder).1, "the body is in the WAL before");
    assert_eq!(pass(&mut db, day(40), 30, None), 2);
    assert_eq!(owed(&db), Some(1));
    assert_eq!(settle(&db), Ok(true));
    assert!(!wal(&folder).1, "the emptied WAL holds no body bytes");
    assert_eq!(owed(&db), Some(0));
    drop(db);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_pass_that_pruned_nothing_does_not_checkpoint() {
    let (folder, mut db) = file_store("nothing");
    logged(&mut db, &[Row::Plugin(day(39))]);
    assert_eq!(pass(&mut db, day(40), 30, None), 0);
    let before = wal(&folder);
    assert!(before.0 > 0 && before.1);
    assert_eq!(settle(&db), Ok(true));
    assert_eq!(wal(&folder), before);
    drop(db);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_rolled_back_pass_owes_no_checkpoint() {
    let mut db = store();
    logged(&mut db, &[Row::Plugin(day(1))]);
    let tx = db.transaction().unwrap();
    assert_eq!(
        prune(&tx, day(40), 30, None, EMIT_PASS),
        Ok(Pruned {
            tombstoned: 1,
            capped: false
        })
    );
    tx.rollback().unwrap();
    assert_eq!(owed(&db), None);
    assert_eq!(tombstoned(&db), [(1, false)]);
}

#[test]
fn a_busy_checkpoint_logs_and_the_request_still_succeeds_and_the_next_pass_retries() {
    let (folder, mut db) = file_store("busy");
    logged(&mut db, &[Row::Plugin(day(1)), Row::Plugin(day(39))]);
    assert_eq!(pass(&mut db, day(40), 30, None), 1);
    let reader = Connection::open(folder.join("engine.db")).unwrap();
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM state_log;")
        .unwrap();
    assert_eq!(settle(&db), Ok(false));
    assert!(wal(&folder).1, "a busy checkpoint leaves the old frames");
    assert_eq!(owed(&db), Some(1));
    reader.execute_batch("COMMIT").unwrap();
    drop(reader);
    assert_eq!(pass(&mut db, day(40), 30, None), 0);
    assert_eq!(settle(&db), Ok(true));
    assert!(!wal(&folder).1, "the emptied WAL holds no body bytes");
    drop(db);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_tick_pass_walks_at_most_16384_and_tombstones_at_most_4096() {
    let mut db = store();
    let mut rows = vec![Row::Ide(day(1)); TICK_PASS.walk - 2];
    rows.extend([Row::Plugin(day(1)); 3]);
    logged(&mut db, &rows);
    assert_eq!(
        pass_with(&mut db, day(40), 30, None, TICK_PASS),
        Pruned {
            tombstoned: 2,
            capped: true
        }
    );
    assert_eq!(swept(&db), TICK_PASS.walk as i64);
    assert_eq!(
        pass_with(&mut db, day(40), 30, None, TICK_PASS),
        Pruned {
            tombstoned: 1,
            capped: false
        }
    );

    let mut db = store();
    logged(
        &mut db,
        &vec![Row::Plugin(day(1)); TICK_PASS.tombstones + 4],
    );
    assert_eq!(
        pass_with(&mut db, day(40), 30, None, TICK_PASS),
        Pruned {
            tombstoned: TICK_PASS.tombstones as u64,
            capped: true
        }
    );
    assert_eq!(
        pass_with(&mut db, day(40), 30, None, TICK_PASS),
        Pruned {
            tombstoned: 4,
            capped: false
        }
    );
    assert!(tombstoned(&db).iter().all(|row| row.1));
}

/// A pass says capped only when its walk or tombstone cap stopped it: a stop at a row
/// inside the window, at the cursor minimum or at the log's end is not capped.
#[test]
fn a_pass_says_capped_only_when_a_cap_stopped_it() {
    let not_capped = |tombstoned| Pruned {
        tombstoned,
        capped: false,
    };
    let mut db = store();
    logged(
        &mut db,
        &[
            Row::Plugin(day(1)),
            Row::Plugin(day(1)),
            Row::Plugin(day(39)),
        ],
    );
    assert_eq!(
        pass_with(&mut db, day(40), 30, None, EMIT_PASS),
        not_capped(2)
    );

    let mut db = store();
    logged(&mut db, &[Row::Plugin(day(1)); 3]);
    assert_eq!(
        pass_with(&mut db, day(40), 30, Some(1), EMIT_PASS),
        not_capped(1)
    );

    let mut db = store();
    logged(&mut db, &[Row::Plugin(day(1)); 2]);
    assert_eq!(
        pass_with(&mut db, day(40), 30, None, EMIT_PASS),
        not_capped(2)
    );
    assert_eq!(
        pass_with(&mut db, day(40), 30, None, EMIT_PASS),
        not_capped(0)
    );

    let mut db = store();
    let mut rows = vec![Row::Ide(day(1)); EMIT_PASS.walk];
    rows.push(Row::Plugin(day(1)));
    logged(&mut db, &rows);
    assert_eq!(
        pass_with(&mut db, day(40), 30, None, EMIT_PASS),
        Pruned {
            tombstoned: 0,
            capped: true
        }
    );
    assert_eq!(
        pass_with(&mut db, day(40), 30, None, EMIT_PASS),
        not_capped(1)
    );
}

/// Counts every write to the watermark row from now on. Input: the store. Output: the
/// shared count.
fn swept_writes(db: &Connection) -> std::sync::Arc<std::sync::atomic::AtomicU32> {
    let writes = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let seen = std::sync::Arc::clone(&writes);
    db.update_hook(Some(
        move |_: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
            if table == "plugin_events_swept" {
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        },
    ))
    .unwrap();
    writes
}

/// `settle` checkpoints first and clears the owed mark only after the checkpoint emptied
/// the WAL: a busy checkpoint writes the mark not at all, so a crash at any point leaves
/// it owed, and a successful one clears it with one write.
#[test]
fn the_owed_mark_stays_until_a_checkpoint_succeeds() {
    let (folder, mut db) = file_store("owed");
    logged(&mut db, &[Row::Plugin(day(1))]);
    assert_eq!(pass(&mut db, day(40), 30, None), 1);
    assert_eq!(owed(&db), Some(1));
    let writes = swept_writes(&db);
    let reader = Connection::open(folder.join("engine.db")).unwrap();
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM state_log;")
        .unwrap();
    assert_eq!(settle(&db), Ok(false));
    assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(owed(&db), Some(1));
    reader.execute_batch("COMMIT").unwrap();
    drop(reader);
    assert_eq!(settle(&db), Ok(true));
    assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(owed(&db), Some(0));
    assert!(!wal(&folder).1);
    drop(db);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// A pass that tombstoned after `settle` read the watermark moved it, so the clear `settle`
/// runs with the watermark it read leaves the new pass's mark owed; the read watermark
/// clears it.
#[test]
fn a_clear_at_an_old_watermark_leaves_the_mark_owed() {
    let mut db = store();
    logged(&mut db, &[Row::Plugin(day(1)), Row::Plugin(day(1))]);
    assert_eq!(
        pass_with(&mut db, day(40), 30, Some(1), EMIT_PASS).tombstoned,
        1
    );
    let read = swept(&db);
    assert_eq!(pass(&mut db, day(40), 30, None), 1);
    assert!(swept(&db) > read);
    db.execute(OWED_CLEAR_SQL, [read]).unwrap();
    assert_eq!(owed(&db), Some(1));
    db.execute(OWED_CLEAR_SQL, [swept(&db)]).unwrap();
    assert_eq!(owed(&db), Some(0));
}

#[test]
fn pending_says_work_only_for_an_old_row_under_the_floor_and_writes_nothing() {
    let mut db = store();
    crate::state_log::ensure(&db).unwrap();
    assert_eq!(pending(&db, day(40), 30, None), Ok(false));
    logged(&mut db, &[Row::Plugin(day(1)), Row::Plugin(day(39))]);
    let before = db.total_changes();
    assert_eq!(pending(&db, day(40), 30, None), Ok(true));
    assert_eq!(pending(&db, day(40), 30, Some(1)), Ok(true));
    assert_eq!(pending(&db, day(40), 30, Some(0)), Ok(false));
    assert_eq!(pending(&db, day(20), 30, None), Ok(false));
    assert_eq!(db.total_changes(), before);
    assert_eq!(pass(&mut db, day(40), 30, None), 1);
    assert_eq!(pending(&db, day(40), 30, None), Ok(false));
    assert_eq!(
        pending(&db, day(40), 0, None),
        Err(StorageError("plugin_events_keep_bounds".into()))
    );
}
