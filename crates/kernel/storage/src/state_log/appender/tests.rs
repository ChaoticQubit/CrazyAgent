use super::*;
use crate::state_log::{BODY_BYTES_MAX, KIND_BYTES_MAX, PLUGIN_ID_KIND_BYTES_MAX};
use rusqlite::Connection;
use std::cell::Cell;

/// A store at `state` revision 4 holding one `events` row and one log event at revision 3,
/// as the engine leaves them. Input: none. Output: the connection.
fn store() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
        INSERT INTO state VALUES (1, 4);
        CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);
        INSERT INTO events VALUES (3, 'three');",
    )
    .unwrap();
    crate::state_log::ensure(&db).unwrap();
    db.execute(
        "INSERT INTO state_log VALUES (1,3,'worktrees','Kept',1,0,x'00')",
        [],
    )
    .unwrap();
    db
}

/// What the rows compare: the `state` revision, every `events` row as cursor and body, and
/// every log row as seq, revision and body.
type Written = (i64, Vec<(i64, String)>, Vec<(i64, i64, Vec<u8>)>);

/// What the rows compare, read from the store. Input: the open transaction. Output: the
/// [`Written`] three, in a form that compares.
fn written(tx: &Transaction<'_>) -> Written {
    let revision = tx
        .query_row("SELECT revision FROM state WHERE id=1", [], |row| {
            row.get(0)
        })
        .unwrap();
    let events = tx
        .prepare("SELECT cursor, body FROM events ORDER BY cursor")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let log = tx
        .prepare("SELECT seq, revision, body FROM state_log ORDER BY seq")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    (revision, events, log)
}

/// A fence that refuses every check. Output: the hook.
fn refusing() -> FenceCheck {
    Box::new(|_| Err(StorageError("fence_refused".into())))
}

/// A name set holding the names these rows write. Input: the name. Output: it, or none.
fn any(name: &str) -> Option<AggregateName> {
    ["worktrees", "ide"]
        .into_iter()
        .find(|known| *known == name)
        .map(AggregateName::new)
}

/// A name set that holds only `ide`. Input: the name. Output: `ide`, or none.
fn ide_only(name: &str) -> Option<AggregateName> {
    (name == "ide").then(|| AggregateName::new("ide"))
}

/// A fence that passes every check. Output: the hook.
fn passing() -> FenceCheck {
    Box::new(|_| Ok(()))
}

/// A refusing fence stops `owner` and `own` before any write, inside the open transaction:
/// the log, the `state` revision and `events` stay as they were, and `own` never builds the
/// `events` body. The same calls with a passing fence open, so the refusal is the hook's.
#[test]
fn a_refusing_fence_leaves_the_log_the_revision_and_events_unchanged() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let before = written(&tx);
    let built = Cell::new(false);
    let owner = Appender::owner(&tx, 4, refusing(), any);
    assert_eq!(owner.err(), Some(StorageError("fence_refused".into())));
    let own = Appender::own(&tx, refusing(), any, |_| {
        built.set(true);
        Ok("body".into())
    });
    assert_eq!(own.err(), Some(StorageError("fence_refused".into())));
    assert!(!built.get(), "the body is built after the fence");
    assert_eq!(written(&tx), before);
    assert!(Appender::owner(&tx, 4, passing(), any).is_ok());
    let opened = Appender::own(&tx, passing(), any, |revision| Ok(format!("r{revision}"))).unwrap();
    assert_eq!(opened.revision(), 5);
    assert_eq!(written(&tx).0, 5);
    assert!(written(&tx).1.contains(&(5, "r5".to_owned())));
}

/// `project` checks the fence again before its apply: a fence that passed at the start and
/// refuses now stops the apply from running.
#[test]
fn a_fence_that_refuses_after_the_start_stops_project_before_its_apply() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let checks = std::rc::Rc::new(Cell::new(0));
    let counted = std::rc::Rc::clone(&checks);
    let fence: FenceCheck = Box::new(move |_| {
        let checks = &counted;
        checks.set(checks.get() + 1);
        if checks.get() == 1 {
            Ok(())
        } else {
            Err(StorageError("fence_refused".into()))
        }
    });
    let appender = Appender::owner(&tx, 4, fence, any).unwrap();
    let applied = Cell::new(false);
    let projected = appender.project(|_| {
        applied.set(true);
        Ok::<_, StorageError>(())
    });
    assert_eq!(projected.err(), Some(StorageError("fence_refused".into())));
    assert!(!applied.get(), "the apply runs only after the fence passed");
    assert_eq!(checks.get(), 2);
}

/// An `events` body one byte over [`BODY_BYTES_MAX`] is refused before any write, inside
/// the open transaction; a body of exactly the bound is written as text.
#[test]
fn an_events_body_over_the_bound_is_refused_and_nothing_is_written() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let before = written(&tx);
    let over = Appender::own(&tx, passing(), any, |_| Ok("a".repeat(BODY_BYTES_MAX + 1)));
    assert_eq!(
        over.err(),
        Some(StorageError("state_log_body_bounds".into()))
    );
    assert_eq!(written(&tx), before);
    Appender::own(&tx, passing(), any, |_| Ok("a".repeat(BODY_BYTES_MAX))).unwrap();
    let kind: String = tx
        .query_row(
            "SELECT typeof(body) FROM events WHERE cursor=5",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kind, "text");
}

/// A name the engine's check refuses is refused by an append and by a
/// snapshot with `state_log_aggregate_unknown` before any row is written, while a name it
/// reads still appends.
#[test]
fn a_name_the_engine_check_refuses_is_refused_by_an_append_and_a_snapshot() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let mut log = Appender::owner(&tx, 4, passing(), ide_only).unwrap();
    let before = written(&tx);
    let custom = AggregateName::new("custom");
    let draft = |aggregate| Draft {
        aggregate,
        kind: "Tick",
        schema: 1,
        at_ms: 1,
        body: b"{}",
    };
    let chunk = vec![Chunk {
        table: "t".into(),
        rows: Vec::new(),
    }];

    let appended = log.append(&draft(custom));
    let snapshot = log.snapshot(custom, 1, chunk);

    let unknown = Some(StorageError("state_log_aggregate_unknown".into()));
    assert_eq!(appended.err(), unknown);
    assert_eq!(snapshot.err(), unknown);
    assert_eq!(written(&tx), before);
    assert_eq!(log.append(&draft(AggregateName::new("ide"))).unwrap(), 2);
}

/// A statement on the shared transaction that moves the `state` revision between two
/// appends makes the next append refuse as stale and write nothing, so no event is logged
/// at a revision the store has left.
#[test]
fn an_append_after_the_state_revision_moved_is_refused_as_stale() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let mut log = Appender::owner(&tx, 4, passing(), any).unwrap();
    let draft = Draft {
        aggregate: AggregateName::new("ide"),
        kind: "Tick",
        schema: 1,
        at_ms: 1,
        body: b"{}",
    };
    assert_eq!(log.append(&draft).unwrap(), 2);
    tx.execute("UPDATE state SET revision=revision+1 WHERE id=1", [])
        .unwrap();
    let before = written(&tx);

    let appended = log.append(&draft);

    assert_eq!(
        appended.err(),
        Some(StorageError("state_log_revision_stale".into()))
    );
    assert_eq!(written(&tx), before);
}

/// The stored kinds of every log row, in seq order. Input: the open transaction. Output:
/// the kinds.
fn kinds(tx: &Transaction<'_>) -> Vec<String> {
    tx.prepare("SELECT kind FROM state_log ORDER BY seq")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A plugin draft of `kind` on `ide`, for the plugin append rows. Input: the kind. Output:
/// the draft.
fn plugin_draft(kind: &str) -> Draft<'_> {
    Draft {
        aggregate: AggregateName::new("ide"),
        kind,
        schema: 1,
        at_ms: 1,
        body: b"{}",
    }
}

/// The plugin append stores `plugin.<id>.<Kind>`, with the id the caller hands in, at the
/// appender's revision and next seq, beside a general append in the same transaction.
#[test]
fn the_stored_kind_is_plugin_dot_provider_id_dot_kind_from_the_binding() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let mut log = Appender::owner(&tx, 4, passing(), any).unwrap();
    assert_eq!(
        log.append_plugin("note-p", &plugin_draft("NoteWritten"))
            .unwrap(),
        2
    );
    assert_eq!(log.append(&plugin_draft("Tick")).unwrap(), 3);
    assert_eq!(
        log.append_plugin("ctx9", &plugin_draft("Bundled2"))
            .unwrap(),
        4
    );
    assert_eq!(
        kinds(&tx),
        [
            "Kept",
            "plugin.note-p.NoteWritten",
            "Tick",
            "plugin.ctx9.Bundled2"
        ]
    );
}

/// One log row in full: seq with its SQLite type, revision, aggregate, kind, schema, at_ms
/// and body.
type Row = (i64, String, i64, String, String, i64, i64, Vec<u8>);

/// Every log row in full, in seq order. Input: the open transaction. Output: the rows.
fn rows(tx: &Transaction<'_>) -> Vec<Row> {
    tx.prepare(
        "SELECT seq, typeof(seq), revision, aggregate, kind, schema, at_ms, body
         FROM state_log ORDER BY seq",
    )
    .unwrap()
    .query_map([], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
            row.get(5)?,
            row.get(6)?,
            row.get(7)?,
        ))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// The `ide` event these rows append. Output: the draft.
fn tick() -> Draft<'static> {
    Draft {
        aggregate: AggregateName::new("ide"),
        kind: "Tick",
        schema: 2,
        at_ms: 7,
        body: b"{\"n\":1}",
    }
}

#[test]
fn an_append_writes_the_next_seq_after_the_last_and_every_column_as_drafted() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let mut log = Appender::owner(&tx, 4, passing(), any).unwrap();

    assert_eq!(log.append(&tick()).unwrap(), 2);

    assert_eq!(
        rows(&tx),
        vec![
            (
                1,
                "integer".into(),
                3,
                "worktrees".into(),
                "Kept".into(),
                1,
                0,
                vec![0]
            ),
            (
                2,
                "integer".into(),
                4,
                "ide".into(),
                "Tick".into(),
                2,
                7,
                b"{\"n\":1}".to_vec()
            ),
        ]
    );
}

/// The general append keeps refusing any kind outside 1 to 64 letters and digits, so no
/// engine writer can store a plugin-shaped kind and pose as a plugin.
#[test]
fn the_general_append_still_refuses_a_dotted_kind() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let mut log = Appender::owner(&tx, 4, passing(), any).unwrap();
    let before = written(&tx);
    for kind in ["plugin.note-p.NoteWritten", "a.b", "a-b"] {
        assert_eq!(
            log.append(&plugin_draft(kind)).err(),
            Some(StorageError("state_log_kind".into()))
        );
    }
    assert_eq!(written(&tx), before);
}

/// The plugin append refuses, before any write, an id outside the plugin id shape, a Kind
/// outside 1 to 64 letters and digits, a stored kind over 64 bytes, and the body bounds the
/// general append keeps; an id and Kind of 56 bytes together fit exactly.
#[test]
fn the_plugin_append_refuses_a_kind_over_64_or_a_bad_id_or_kind_charset() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let mut log = Appender::owner(&tx, 4, passing(), any).unwrap();
    let before = written(&tx);
    let kind_error = Some(StorageError("state_log_plugin_kind".into()));
    let id_fits = "p".repeat(28);
    let kind_fits = "K".repeat(PLUGIN_ID_KIND_BYTES_MAX - 28);
    let kind_over = "K".repeat(PLUGIN_ID_KIND_BYTES_MAX - 27);
    for (plugin, kind) in [
        ("", "Kind"),
        ("Note", "Kind"),
        ("-note", "Kind"),
        ("note_p", "Kind"),
        ("note.p", "Kind"),
        ("note", ""),
        ("note", "Kind.Two"),
        ("note", "Kind-Two"),
        (id_fits.as_str(), kind_over.as_str()),
    ] {
        assert_eq!(
            log.append_plugin(plugin, &plugin_draft(kind)).err(),
            kind_error,
            "{plugin} {kind}"
        );
    }
    let big = vec![b'x'; BODY_BYTES_MAX + 1];
    let oversized = Draft {
        body: &big,
        ..plugin_draft("Kind")
    };
    assert_eq!(
        log.append_plugin("note", &oversized).err(),
        Some(StorageError("state_log_body_bounds".into()))
    );
    assert_eq!(written(&tx), before);
    assert_eq!(
        log.append_plugin(&id_fits, &plugin_draft(&kind_fits))
            .unwrap(),
        2
    );
    assert_eq!(kinds(&tx)[1].len(), KIND_BYTES_MAX);
}

#[test]
fn the_first_append_to_an_empty_log_is_seq_one() {
    let mut db = store();
    db.execute("DELETE FROM state_log", []).unwrap();
    let tx = db.transaction().unwrap();
    let mut log = Appender::owner(&tx, 4, passing(), any).unwrap();

    assert_eq!(log.append(&tick()).unwrap(), 1);

    assert_eq!(
        rows(&tx),
        vec![(
            1,
            "integer".into(),
            4,
            "ide".into(),
            "Tick".into(),
            2,
            7,
            b"{\"n\":1}".to_vec()
        )]
    );
}

#[test]
fn an_append_past_the_last_seq_is_refused_and_writes_no_row() {
    let mut db = store();
    db.execute(
        "INSERT INTO state_log VALUES (?1,3,'worktrees','Kept',1,0,x'00')",
        [i64::MAX],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    let mut log = Appender::owner(&tx, 4, passing(), any).unwrap();
    let before = rows(&tx);

    let appended = log.append(&tick());

    assert_eq!(
        appended.err(),
        Some(StorageError("state_log_seq_exhausted".into()))
    );
    assert_eq!(rows(&tx), before);
    assert!(
        rows(&tx).iter().all(|row| row.1 == "integer"),
        "no seq turned REAL"
    );
}

#[test]
fn the_read_before_an_append_never_scans_the_log() {
    let db = store();
    let plan: Vec<String> = db
        .prepare(&format!("EXPLAIN QUERY PLAN {LAST}"))
        .unwrap()
        .query_map([], |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();

    assert!(!plan.is_empty(), "SQLite planned the read");
    assert!(
        !plan
            .iter()
            .any(|detail| detail.starts_with("SCAN state_log")),
        "the read scans the whole log: {plan:#?}"
    );
}

/// Rewinding the count after a rolled back batch frees the allowance the batch spent, and
/// the next append takes the seq the rolled back rows held.
#[test]
fn rewinding_to_a_mark_restores_the_transaction_allowance_after_a_rollback() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let mut log = Appender::owner(&tx, 4, passing(), any).unwrap();
    assert_eq!(log.appended(), 0);
    log.append(&plugin_draft("One")).unwrap();
    let mark = log.appended();
    tx.execute_batch("SAVEPOINT batch").unwrap();
    log.append(&plugin_draft("Two")).unwrap();
    log.append(&plugin_draft("Three")).unwrap();
    assert_eq!(log.appended(), 3);
    tx.execute_batch("ROLLBACK TO batch; RELEASE batch")
        .unwrap();
    log.rewind(mark);
    assert_eq!(log.appended(), 1);
    assert_eq!(log.append(&plugin_draft("Four")).unwrap(), 3);
    assert_eq!(log.appended(), 2);
}

/// A rewind past what the transaction appended is a caller bug and panics.
#[test]
#[should_panic(expected = "a rewind goes back, never forward")]
fn rewinding_past_the_appended_count_panics() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let mut log = Appender::owner(&tx, 4, passing(), any).unwrap();
    log.rewind(1);
}
