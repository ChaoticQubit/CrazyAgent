use super::*;
use rusqlite::{Connection, params};

/// A store with the `state` row, the `events` table, the log and the namespace tables, as the
/// engine opens one once a write has logged. Output: the connection.
fn store() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
        CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);
        INSERT INTO state VALUES (1,0);",
    )
    .unwrap();
    crate::state_log::ensure(&db).unwrap();
    crate::namespace::initialize(&db).unwrap();
    db
}

/// Writes one log row as it is, past the append checks, so a row can hold any stored kind.
/// Inputs: the store, the seq, the aggregate, the kind and the body. Output: none.
fn row(db: &Connection, seq: u64, aggregate: &str, kind: &str, body: &[u8]) {
    db.execute(
        "INSERT INTO state_log (seq, revision, aggregate, kind, schema, at_ms, body)
         VALUES (?1, ?1, ?2, ?3, 1, ?4, ?5)",
        params![seq as i64, aggregate, kind, (seq * 10) as i64, body],
    )
    .unwrap();
}

/// The seqs of a page in order. Input: the page. Output: the seqs.
fn seqs(page: &Page) -> Vec<u64> {
    page.events.iter().map(|event| event.seq).collect()
}

#[test]
fn a_store_with_no_log_reads_an_empty_page() {
    let db = Connection::open_in_memory().unwrap();
    let page = read(&db, &["plugin.a.Done"], 0).unwrap();
    assert!(page.events.is_empty());
    assert_eq!((page.next, page.more), (0, false));
}

#[test]
fn an_empty_kind_set_reads_an_empty_page() {
    let db = store();
    row(&db, 1, "plugins", "plugin.a.Done", b"{}");
    let page = read(&db, &[], 0).unwrap();
    assert!(page.events.is_empty());
    assert_eq!((page.next, page.more), (0, false));
}

#[test]
fn only_the_named_kinds_after_the_cursor_come_back_in_seq_order() {
    let db = store();
    row(&db, 1, "plugins", "plugin.a.Done", b"1");
    row(&db, 2, "plugins", "plugin.a.Started", b"2");
    row(&db, 3, "plugins", "plugin.b.Done", b"3");
    row(&db, 4, "plugins", "plugin.a.Done", b"4");
    row(&db, 5, "plugins", "plugin.a.Started", b"5");
    let page = read(&db, &["plugin.a.Started", "plugin.a.Done"], 1).unwrap();
    assert_eq!(seqs(&page), vec![2, 4, 5]);
    let first = &page.events[0];
    assert_eq!(first.kind, "plugin.a.Started");
    assert_eq!((first.at_ms, first.body.as_slice()), (20, b"2".as_slice()));
    assert_eq!((page.next, page.more), (5, false));
}

#[test]
fn a_kind_under_another_aggregate_never_comes_back() {
    let db = store();
    row(&db, 1, "settings", "plugin.a.Done", b"x");
    row(&db, 2, "plugins", "plugin.a.Done", b"y");
    let page = read(&db, &["plugin.a.Done"], 0).unwrap();
    assert_eq!(seqs(&page), vec![2]);
}

#[test]
fn a_kind_named_twice_reads_each_event_once() {
    let db = store();
    row(&db, 1, "plugins", "plugin.a.Done", b"1");
    let page = read(&db, &["plugin.a.Done", "plugin.a.Done"], 0).unwrap();
    assert_eq!(seqs(&page), vec![1]);
}

#[test]
fn a_page_stops_at_64_events_and_resumes_from_next() {
    let db = store();
    for seq in 1..=130 {
        let kind = if seq % 2 == 0 {
            "plugin.a.Even"
        } else {
            "plugin.a.Odd"
        };
        row(&db, seq, "plugins", kind, b"b");
    }
    let kinds = ["plugin.a.Even", "plugin.a.Odd"];
    let first = read(&db, &kinds, 0).unwrap();
    assert_eq!(seqs(&first), (1..=64).collect::<Vec<_>>());
    assert_eq!((first.next, first.more), (64, true));
    let second = read(&db, &kinds, first.next).unwrap();
    assert_eq!(seqs(&second), (65..=128).collect::<Vec<_>>());
    assert_eq!((second.next, second.more), (128, true));
    let last = read(&db, &kinds, second.next).unwrap();
    assert_eq!(seqs(&last), vec![129, 130]);
    assert_eq!((last.next, last.more), (130, false));
}

#[test]
fn a_full_page_of_the_largest_bodies_fits_4_mib() {
    let db = store();
    let body = vec![b'x'; crate::state_log::BODY_BYTES_MAX];
    for seq in 1..=65 {
        row(&db, seq, "plugins", "plugin.a.Big", &body);
    }
    let page = read(&db, &["plugin.a.Big"], 0).unwrap();
    let held: usize = page.events.iter().map(|event| event.body.len()).sum();
    assert_eq!(
        page.events.len(),
        PAGE_BYTES_MAX / crate::state_log::BODY_BYTES_MAX
    );
    assert!(held <= PAGE_BYTES_MAX);
    assert!(page.more);
    assert_eq!(page.next, page.events.last().unwrap().seq);
}

#[test]
fn a_redacted_event_comes_back_with_an_empty_body() {
    let db = store();
    row(
        &db,
        1,
        "plugins",
        "plugin.a.Done",
        crate::state_log::TOMBSTONE,
    );
    let page = read(&db, &["plugin.a.Done"], 0).unwrap();
    assert_eq!(seqs(&page), vec![1]);
    assert!(page.events[0].body.is_empty());
}

#[test]
#[should_panic(expected = "kinds")]
fn more_than_64_kinds_is_a_caller_bug() {
    let db = store();
    let names: Vec<String> = (0..=PAGE_KINDS_MAX)
        .map(|n| format!("plugin.a.K{n}"))
        .collect();
    let kinds: Vec<&str> = names.iter().map(String::as_str).collect();
    let _ = read(&db, &kinds, 0);
}

/// The query plan SQLite picks for the page's per-kind read. Input: the store. Output: the
/// plan's detail lines.
fn plan(db: &Connection) -> Vec<String> {
    db.prepare(&format!("EXPLAIN QUERY PLAN {PAGE_SQL}"))
        .unwrap()
        .query_map(
            params!["plugin.a.Done", 0_i64, PAGE_EVENTS_MAX as i64 + 1],
            |row| row.get::<_, String>(3),
        )
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn events_read_plan_uses_state_log_plugin_kinds() {
    let db = store();
    let plan = plan(&db);
    assert!(
        plan.iter()
            .any(|line| line.contains("USING") && line.contains("INDEX state_log_plugin_kinds")),
        "{plan:?}"
    );
    assert!(!plan.iter().any(|line| line.contains("SCAN")), "{plan:?}");
    assert!(
        !plan.iter().any(|line| line.contains("TEMP B-TREE")),
        "{plan:?}"
    );
}

#[test]
fn a_store_whose_log_came_first_gets_the_index_at_initialize() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE state_log (seq INTEGER PRIMARY KEY, revision INTEGER NOT NULL,
         aggregate TEXT NOT NULL, kind TEXT NOT NULL, schema INTEGER NOT NULL,
         at_ms INTEGER NOT NULL, body BLOB NOT NULL);",
    )
    .unwrap();
    crate::namespace::initialize(&db).unwrap();
    assert!(indexed(&db));
}

#[test]
fn a_store_with_no_log_gets_the_index_with_its_first_log_table() {
    let db = Connection::open_in_memory().unwrap();
    crate::namespace::initialize(&db).unwrap();
    assert!(!indexed(&db));
    crate::state_log::ensure(&db).unwrap();
    assert!(indexed(&db));
}

/// Whether the store holds the plugin kinds index. Input: the store. Output: true when it
/// does.
fn indexed(db: &Connection) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name=?1)",
        [PLUGIN_KINDS_INDEX],
        |row| row.get(0),
    )
    .unwrap()
}
