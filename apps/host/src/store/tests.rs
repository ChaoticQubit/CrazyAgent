use super::{open, reader};
use crate::poll_support::poll_until;
use kernel_common::names::ENGINE_DATABASE;
use rusqlite::Connection;
use std::time::{Duration, Instant};

mod after;
mod copies;
mod guard;
mod old;

/// The names of every table a store holds, sorted. Input: the connection. Output: the names.
fn tables(db: &Connection) -> Vec<String> {
    let mut statement = db
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A fresh state root holds a store with the state row at 0, the events table, and the
/// kernel's namespace, emit and subscription tables, in a write-ahead log.
#[test]
fn a_fresh_state_root_gets_every_table_the_host_needs() {
    let root = tempfile::tempdir().unwrap();
    let db = open(root.path()).unwrap();
    let held = tables(&db);
    for name in [
        "state",
        "events",
        "plugin_emit_minutes",
        "plugin_events_keep_settings",
        "plugin_events_swept",
        "plugin_cursors",
        "app_plugin_state",
        "fs_home_saved",
    ] {
        assert!(held.iter().any(|table| table == name), "{name} in {held:?}");
    }
    let revision: i64 = db
        .query_row("SELECT revision FROM state WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(revision, 0);
    let mode: String = db
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    assert!(root.path().join(ENGINE_DATABASE).is_file());
}

/// A second open keeps the revision a first writer moved and makes nothing twice.
#[test]
fn opening_again_keeps_what_the_store_holds() {
    let root = tempfile::tempdir().unwrap();
    let first = open(root.path()).unwrap();
    first
        .execute("UPDATE state SET revision = 7 WHERE id = 1", [])
        .unwrap();
    let before = tables(&first);
    let second = open(root.path()).unwrap();
    let revision: i64 = second
        .query_row("SELECT revision FROM state WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(revision, 7);
    assert_eq!(tables(&second), before);
}

/// A reader sees the writer's rows and refuses every write.
#[test]
fn a_reader_reads_the_store_and_cannot_write_to_it() {
    let root = tempfile::tempdir().unwrap();
    let writer = open(root.path()).unwrap();
    writer
        .execute("UPDATE state SET revision = 3 WHERE id = 1", [])
        .unwrap();
    let read = reader(root.path()).unwrap();
    let revision: i64 = read
        .query_row("SELECT revision FROM state WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(revision, 3);
    assert!(
        read.execute("UPDATE state SET revision = 9 WHERE id = 1", [])
            .is_err()
    );
}

/// A reader never makes a store: a state root with none refuses with its fixed code.
#[test]
fn a_reader_of_a_missing_store_refuses_with_a_fixed_code() {
    let root = tempfile::tempdir().unwrap();
    let refusal = reader(root.path()).unwrap_err();
    assert_eq!(refusal.0, "host_store_open");
    assert!(!root.path().join(ENGINE_DATABASE).exists());
}

/// A store path that cannot open is refused with the fixed code and no SQLite text.
#[test]
fn a_store_path_that_will_not_open_is_refused_with_a_fixed_code() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(ENGINE_DATABASE)).unwrap();
    let refusal = open(root.path()).unwrap_err();
    assert_eq!(refusal.0, "host_store_open");
}

/// Every refusal of an open has one line of plain words, and no code is in it.
#[test]
fn every_refusal_of_an_open_is_told_in_words() {
    let folder = std::path::Path::new("/data/with\na break");
    for code in [
        "open",
        "wal_refused",
        "schema",
        "linked",
        "held",
        "damaged",
        "newer",
        "unknown",
        "copy",
        "upgrade",
    ] {
        let words = super::words(&format!("host_store_{code}"), folder);
        let words = words.unwrap_or_else(|| panic!("{code} has no words"));
        assert!(
            !words.contains("host_") && words.lines().count() == 1,
            "{words}"
        );
        assert!(words.ends_with('.'), "{words}");
    }
    assert_eq!(super::words("host_already_running", folder), None);
}

/// A connection holding the store to itself, as the last writer does while it closes. Input:
/// the state root. Output: the connection, whose drop lets the store go.
fn alone(root: &std::path::Path) -> Connection {
    let db = open(root).unwrap();
    db.execute_batch("PRAGMA locking_mode=EXCLUSIVE; UPDATE state SET revision=1 WHERE id=1;")
        .unwrap();
    db
}

/// A reader opened while the store is held for longer than a writer waits reads once it is let
/// go, and one that is never let go is refused as held.
#[test]
fn a_reader_waits_out_a_store_held_for_a_moment() {
    let root = tempfile::tempdir().unwrap();
    let holder = alone(root.path());
    let let_go = std::thread::spawn(move || {
        let began = Instant::now();
        let held = poll_until(began + Duration::from_secs(30), || {
            began.elapsed() >= Duration::from_millis(600)
        });
        assert!(held);
        drop(holder);
    });
    let read = reader(root.path()).and_then(|db| {
        db.query_row("SELECT revision FROM state", [], |row| row.get::<_, i64>(0))
            .map_err(|error| super::refused(&error.to_string()))
    });
    assert_eq!(read.map_err(|refusal| refusal.0), Ok(1));
    let_go.join().unwrap();
    let held = alone(root.path());
    assert_eq!(
        reader(root.path()).err().map(|refusal| refusal.0),
        Some("host_store_held".to_owned())
    );
    drop(held);
}
