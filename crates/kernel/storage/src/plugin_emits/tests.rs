use super::*;
use rusqlite::Connection;

/// A store holding only the budget table. Output: the connection.
fn store() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    initialize(&db).unwrap();
    db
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
    assert_eq!(admit(&db, "note-p", at(10), 599), Ok(true));
    assert_eq!(admit(&db, "note-p", at(10) + 59_999, 1), Ok(true));
    let full = rows(&db);
    assert_eq!(full, [("note-p".to_owned(), 10, 600)]);
    assert_eq!(admit(&db, "note-p", at(10) + 1, 1), Ok(false));
    assert_eq!(rows(&db), full);
    assert_eq!(admit(&db, "other-p", at(10), 1), Ok(true));
    assert_eq!(admit(&db, "note-p", at(11), 1), Ok(true));
}

#[test]
fn the_hour_cap_passes_20000_over_60_minutes_and_refuses_20001_with_no_append() {
    let db = store();
    for minute in 0..34 {
        assert_eq!(admit(&db, "note-p", at(minute), 588), Ok(true));
    }
    assert_eq!(admit(&db, "note-p", at(34), 8), Ok(true));
    assert_eq!(admit(&db, "note-p", at(59), 1), Ok(false));
    let held = rows(&db);
    assert_eq!(held.iter().map(|row| row.2).sum::<i64>(), 20_000);
    assert_eq!(admit(&db, "note-p", at(59), 1), Ok(false));
    assert_eq!(rows(&db), held);
    assert_eq!(admit(&db, "note-p", at(60), 1), Ok(true));
}

#[test]
fn a_batch_one_over_the_minute_or_hour_budget_appends_none() {
    let db = store();
    assert_eq!(admit(&db, "note-p", at(1), 500), Ok(true));
    assert_eq!(admit(&db, "note-p", at(1), 101), Ok(false));
    assert_eq!(admit(&db, "note-p", at(1), 100), Ok(true));
    assert_eq!(rows(&db), [("note-p".to_owned(), 1, 600)]);
}

#[test]
fn minute_rows_older_than_60_minutes_drop_out_of_the_hour_and_are_deleted() {
    let db = store();
    assert_eq!(admit(&db, "note-p", at(100), 600), Ok(true));
    assert_eq!(admit(&db, "note-p", at(101), 600), Ok(true));
    assert_eq!(admit(&db, "other-p", at(100), 5), Ok(true));
    assert_eq!(admit(&db, "note-p", at(160), 1), Ok(true));
    assert_eq!(
        rows(&db),
        [
            ("note-p".to_owned(), 101, 600),
            ("note-p".to_owned(), 160, 1),
            ("other-p".to_owned(), 100, 5),
        ]
    );
    assert_eq!(admit(&db, "note-p", at(161), 1), Ok(true));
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
    assert_eq!(admit(&db, "note-p", at(1), 0), bounds);
    assert_eq!(
        admit(&db, "note-p", at(1), EMITS_PER_MINUTE_MAX + 1),
        bounds
    );
    assert_eq!(admit(&db, "note-p", i64::MAX as u64 + 1, 1), bounds);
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
