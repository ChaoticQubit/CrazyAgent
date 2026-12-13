use super::*;
use rusqlite::Connection;

/// A store holding the cursor table and the log table with `logged` rows, seq 1 to `logged`.
/// Input: the log's row count. Output: the connection.
fn store(logged: i64) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    crate::state_log::ensure(&db).unwrap();
    for seq in 1..=logged {
        db.execute(
            "INSERT INTO state_log VALUES (?1, 1, 'plugins', 'NoteWritten', 1, 0, x'00')",
            [seq],
        )
        .unwrap();
    }
    initialize(&db).unwrap();
    db
}

/// The cursor of `note-p` for `comms`, read on the connection. Input: the store. Output:
/// the cursor's seq and skipped count, none before a start.
fn comms(db: &Connection) -> Option<(u64, u64)> {
    read(db, "note-p", "comms")
        .unwrap()
        .map(|cursor| (cursor.seq, cursor.skipped))
}

#[test]
fn a_new_cursor_starts_at_the_log_max_seq_and_a_second_start_keeps_it() {
    let mut db = store(7);
    assert_eq!(comms(&db), None);
    let tx = db.transaction().unwrap();
    assert_eq!(start(&tx, "note-p", "comms"), Ok(7));
    tx.execute(
        "INSERT INTO state_log VALUES (8, 1, 'plugins', 'NoteWritten', 1, 0, x'00')",
        [],
    )
    .unwrap();
    assert_eq!(start(&tx, "note-p", "comms"), Ok(7));
    tx.commit().unwrap();
    assert_eq!(comms(&db), Some((7, 0)));

    let mut empty = store(0);
    let tx = empty.transaction().unwrap();
    assert_eq!(start(&tx, "note-p", "comms"), Ok(0));
    tx.commit().unwrap();
    assert_eq!(comms(&empty), Some((0, 0)));
}

#[test]
fn a_cursor_moves_only_forward() {
    let mut db = store(9);
    let tx = db.transaction().unwrap();
    assert_eq!(
        advance(&tx, "note-p", "comms", 3, 0),
        Err(error("plugin_cursor_missing"))
    );
    start(&tx, "note-p", "comms").unwrap();
    tx.execute(
        "INSERT INTO state_log VALUES (10, 1, 'plugins', 'NoteWritten', 1, 0, x'00')",
        [],
    )
    .unwrap();
    assert_eq!(advance(&tx, "note-p", "comms", 10, 0), Ok(()));
    for back in [10, 9, 0] {
        assert_eq!(
            advance(&tx, "note-p", "comms", back, 0),
            Err(error("plugin_cursor_backwards")),
            "{back}"
        );
    }
    tx.commit().unwrap();
    assert_eq!(comms(&db), Some((10, 0)));
}

#[test]
fn a_skip_moves_the_cursor_and_counts_the_records_it_passed() {
    let mut db = store(2);
    let tx = db.transaction().unwrap();
    start(&tx, "note-p", "comms").unwrap();
    for seq in 3..=6 {
        tx.execute(
            "INSERT INTO state_log VALUES (?1, 1, 'plugins', 'NoteWritten', 1, 0, x'00')",
            [seq],
        )
        .unwrap();
    }
    advance(&tx, "note-p", "comms", 4, 1).unwrap();
    advance(&tx, "note-p", "comms", 6, 2).unwrap();
    tx.commit().unwrap();
    assert_eq!(comms(&db), Some((6, 3)));
}

#[test]
fn a_rolled_back_advance_keeps_the_cursor() {
    let mut db = store(4);
    let tx = db.transaction().unwrap();
    start(&tx, "note-p", "comms").unwrap();
    tx.commit().unwrap();
    db.execute(
        "INSERT INTO state_log VALUES (5, 1, 'plugins', 'NoteWritten', 1, 0, x'00')",
        [],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    advance(&tx, "note-p", "comms", 5, 1).unwrap();
    tx.rollback().unwrap();
    assert_eq!(comms(&db), Some((4, 0)));
}

#[test]
fn a_dropped_cursor_restarts_at_the_log_max_seq() {
    let mut db = store(3);
    let tx = db.transaction().unwrap();
    start(&tx, "note-p", "comms").unwrap();
    start(&tx, "note-p", "workflow").unwrap();
    tx.execute(
        "INSERT INTO state_log VALUES (4, 1, 'plugins', 'NoteWritten', 1, 0, x'00')",
        [],
    )
    .unwrap();
    advance(&tx, "note-p", "comms", 4, 0).unwrap();
    for seq in 5..=8 {
        tx.execute(
            "INSERT INTO state_log VALUES (?1, 1, 'plugins', 'NoteWritten', 1, 0, x'00')",
            [seq],
        )
        .unwrap();
    }
    assert_eq!(drop_cursor(&tx, "note-p", "comms"), Ok(true));
    assert_eq!(drop_cursor(&tx, "note-p", "comms"), Ok(false));
    tx.commit().unwrap();
    assert_eq!(comms(&db), None);
    assert_eq!(
        read(&db, "note-p", "workflow").unwrap().map(|c| c.seq),
        Some(3)
    );
    let tx = db.transaction().unwrap();
    assert_eq!(start(&tx, "note-p", "comms"), Ok(8));
    tx.commit().unwrap();
    assert_eq!(comms(&db), Some((8, 0)));
}

#[test]
fn every_cursor_lists_in_key_order() {
    let mut db = store(2);
    let tx = db.transaction().unwrap();
    for (plugin, stem) in [
        ("zed-p", "comms"),
        ("note-p", "workflow"),
        ("note-p", "comms"),
    ] {
        start(&tx, plugin, stem).unwrap();
    }
    tx.commit().unwrap();
    let keys: Vec<(String, String, u64)> = all(&db)
        .unwrap()
        .into_iter()
        .map(|cursor| (cursor.plugin, cursor.stem, cursor.seq))
        .collect();
    assert_eq!(
        keys,
        [
            ("note-p".to_owned(), "comms".to_owned(), 2),
            ("note-p".to_owned(), "workflow".to_owned(), 2),
            ("zed-p".to_owned(), "comms".to_owned(), 2),
        ]
    );
}

#[test]
fn a_plugin_or_stem_outside_1_to_64_bytes_is_refused() {
    let mut db = store(1);
    let tx = db.transaction().unwrap();
    let long = "s".repeat(NAME_BYTES_MAX + 1);
    for (plugin, stem) in [
        ("", "comms"),
        ("note-p", ""),
        (long.as_str(), "comms"),
        ("note-p", long.as_str()),
    ] {
        assert_eq!(start(&tx, plugin, stem), Err(error("plugin_cursor_bounds")));
        assert_eq!(
            advance(&tx, plugin, stem, 2, 0),
            Err(error("plugin_cursor_bounds"))
        );
    }
    let fits = "s".repeat(NAME_BYTES_MAX);
    assert_eq!(start(&tx, &fits, &fits), Ok(1));
}

#[test]
fn the_cursor_reads_and_writes_use_the_primary_key() {
    let db = store(1);
    for sql in [READ_SQL, START_SQL, ADVANCE_SQL, DROP_SQL, LAST_SEQ_SQL] {
        let mut statement = db.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let values: [rusqlite::types::Value; 4] = [
            "note-p".to_owned().into(),
            "comms".to_owned().into(),
            1.into(),
            0.into(),
        ];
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
