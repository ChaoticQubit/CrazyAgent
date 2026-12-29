use super::{
    MoveMode, PendingHome, ProjectPending, clear_pending, clear_project_pending, initialize,
    project_pending, record_pending, record_project_pending,
};
use crate::fs_home::landing::{self, FolderMark};
use rusqlite::Connection;
use std::path::PathBuf;

/// A fresh in-memory store with every `fs_home` table. Output: the connection.
fn store() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    initialize(&db).unwrap();
    db
}

/// An absolute path under the temp folder, absolute on every platform. Input: the last
/// part. Output: the path.
fn spot(name: &str) -> PathBuf {
    std::env::temp_dir().join("fs-home-rows").join(name)
}

/// A project move pending inside every bound. Output: the pending.
fn asked() -> ProjectPending {
    ProjectPending {
        request: "req-1".to_owned(),
        exchange: 7,
        project: "proj-1".to_owned(),
        origin: spot("origin"),
        target: spot("home/proj-1"),
        mode: MoveMode::Move,
    }
}

/// Records a project move pending and commits it when the record is accepted. Inputs: the
/// store and the pending. Output: Ok, or the refusal's code.
fn record(db: &mut Connection, pending: &ProjectPending) -> Result<(), String> {
    let tx = db.transaction().unwrap();
    let recorded = record_project_pending(&tx, pending).map_err(|error| error.0);
    if recorded.is_ok() {
        tx.commit().unwrap();
    }
    recorded
}

/// Clears the project move pending of an exchange and commits. Inputs: the store and the
/// exchange. Output: whether a pending was cleared.
fn clear(db: &mut Connection, exchange: u64) -> bool {
    let tx = db.transaction().unwrap();
    let cleared = clear_project_pending(&tx, exchange).unwrap();
    tx.commit().unwrap();
    cleared
}

/// Reads the project move pending. Input: the store. Output: it, None, or the code.
fn read(db: &Connection) -> Result<Option<ProjectPending>, String> {
    project_pending(db).map_err(|error| error.0)
}

#[test]
fn a_project_move_pending_reads_back_as_recorded() {
    let mut db = store();
    let mut copied = asked();
    copied.mode = MoveMode::Copy;
    record(&mut db, &copied).unwrap();
    let read = read(&db).unwrap().expect("a recorded pending reads back");
    assert_eq!(read.request, "req-1", "the pending reads back its request");
    assert_eq!(read.exchange, 7, "the pending reads back its exchange");
    assert_eq!(read.project, "proj-1", "the pending reads back its project");
    assert_eq!(
        read.origin,
        spot("origin"),
        "the pending reads back its origin"
    );
    assert_eq!(
        read.target,
        spot("home/proj-1"),
        "the pending reads back its target"
    );
    assert_eq!(read.mode, MoveMode::Copy, "the pending reads back its mode");
}

#[test]
fn a_second_move_of_one_project_is_refused_and_another_project_has_its_own() {
    let mut db = store();
    record(&mut db, &asked()).unwrap();
    let mut second = asked();
    second.request = "req-2".to_owned();
    second.exchange = 8;
    assert_eq!(
        record(&mut db, &second),
        Err("move_project_in_progress".to_owned()),
        "a second move of one project is refused while one is pending"
    );
    second.project = "proj-2".to_owned();
    assert_eq!(
        record(&mut db, &second),
        Ok(()),
        "another project is not held up"
    );
    assert!(
        clear(&mut db, 8),
        "each pending is cleared by its own exchange"
    );
    let kept = read(&db).unwrap().expect("the first pending stays");
    assert_eq!(
        (kept.request.as_str(), kept.exchange, kept.project.as_str()),
        ("req-1", 7, "proj-1"),
        "the first pending stays as recorded"
    );
}

#[test]
fn a_project_move_pending_is_cleared_only_by_its_exchange() {
    let mut db = store();
    record(&mut db, &asked()).unwrap();
    assert!(
        !clear(&mut db, 8),
        "another exchange never clears the pending"
    );
    assert!(
        read(&db).unwrap().is_some(),
        "the pending stays after another exchange's clear"
    );
    assert!(clear(&mut db, 7), "its own exchange clears the pending");
    assert!(
        read(&db).unwrap().is_none(),
        "nothing is pending after its clear"
    );
}

#[test]
fn a_project_move_pending_out_of_bounds_is_refused_and_nothing_is_recorded() {
    type Case = (&'static str, fn(&mut ProjectPending), &'static str);
    let cases: [Case; 12] = [
        (
            "an empty request",
            |p| p.request.clear(),
            "home_move_request_invalid",
        ),
        (
            "a request of 129 bytes",
            |p| p.request = "r".repeat(129),
            "home_move_request_invalid",
        ),
        (
            "exchange 0",
            |p| p.exchange = 0,
            "home_move_exchange_invalid",
        ),
        (
            "an empty project",
            |p| p.project.clear(),
            "move_project_record_invalid",
        ),
        (
            "a project of 129 bytes",
            |p| p.project = "p".repeat(129),
            "move_project_record_invalid",
        ),
        (
            "a project holding ..",
            |p| p.project = "a..b".to_owned(),
            "move_project_record_invalid",
        ),
        (
            "a project with a drive",
            |p| p.project = "C:x".to_owned(),
            "move_project_record_invalid",
        ),
        (
            "a project of two parts",
            |p| p.project = "a/b".to_owned(),
            "move_project_record_invalid",
        ),
        (
            "a relative origin",
            |p| p.origin = PathBuf::from("relative/origin"),
            "home_move_origin_invalid",
        ),
        (
            "an origin of 1025 bytes",
            |p| p.origin = spot(&"o".repeat(1025)),
            "home_move_origin_invalid",
        ),
        (
            "an origin through ..",
            |p| p.origin = spot("..").join("origin"),
            "home_move_origin_invalid",
        ),
        (
            "a relative target",
            |p| p.target = PathBuf::from("relative/target"),
            "home_move_target_invalid",
        ),
    ];
    for (case, change, code) in cases {
        let mut db = store();
        let mut pending = asked();
        change(&mut pending);
        assert_eq!(
            record(&mut db, &pending),
            Err(code.to_owned()),
            "{case} is refused"
        );
        assert!(read(&db).unwrap().is_none(), "{case} records nothing");
    }
}

#[test]
fn a_stored_project_move_pending_out_of_bounds_reads_as_invalid() {
    let absolute = spot("origin");
    let stored = [
        ("relative/origin", "proj-1", "home_move_origin_invalid"),
        (
            absolute.to_str().unwrap(),
            "a..b",
            "move_project_record_invalid",
        ),
    ];
    for (origin, project, code) in stored {
        let db = store();
        db.execute(
            "INSERT INTO fs_home_project_moves
             (request, exchange, project, origin, target, mode)
             VALUES ('req-1', 7, ?1, ?2, ?3, 'move')",
            [project, origin, spot("home/proj-1").to_str().unwrap()],
        )
        .unwrap();
        assert_eq!(
            read(&db).map(|_| ()),
            Err(code.to_owned()),
            "a stored pending with origin {origin} and project {project} reads as invalid"
        );
    }
}

#[test]
fn the_project_move_pending_and_the_home_move_pending_are_apart() {
    let mut db = store();
    let home = PendingHome {
        request: "home-req".to_owned(),
        exchange: 3,
        origin: spot("old-home"),
        target: spot("new-home"),
        folders: Vec::new(),
    };
    let tx = db.transaction().unwrap();
    record_pending(&tx, &home).unwrap();
    tx.commit().unwrap();
    record(&mut db, &asked()).unwrap();
    let tx = db.transaction().unwrap();
    assert!(
        clear_pending(&tx, 3).unwrap(),
        "the home move clears by its exchange"
    );
    tx.commit().unwrap();
    assert!(
        read(&db).unwrap().is_some(),
        "clearing the home move keeps the project move"
    );
}

#[test]
fn a_pending_move_naming_a_folder_out_of_the_home_is_not_recorded() {
    let mut db = store();
    let home = PendingHome {
        request: "home-req".to_owned(),
        exchange: 3,
        origin: spot("old-home"),
        target: spot("new-home"),
        folders: vec!["../x".to_owned()],
    };
    let tx = db.transaction().unwrap();
    assert_eq!(
        record_pending(&tx, &home).map_err(|error| error.0),
        Err("home_folder_name_invalid".to_owned()),
        "a folder named out of the home is refused"
    );
    tx.commit().unwrap();
    assert!(super::pending(&db).unwrap().is_none());
}

#[test]
fn a_store_that_held_one_move_at_a_time_takes_one_for_each_project() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE fs_home_project_pending (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
             request TEXT NOT NULL, exchange INTEGER NOT NULL, project TEXT NOT NULL,
             origin TEXT NOT NULL, target TEXT NOT NULL, mode TEXT NOT NULL
         );
         CREATE TABLE fs_home_project_landing (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
             exchange INTEGER NOT NULL, device INTEGER NOT NULL, inode INTEGER NOT NULL,
             made_ns INTEGER
         );",
    )
    .unwrap();
    initialize(&db).unwrap();
    let mut second = asked();
    second.exchange = 8;
    second.project = "proj-2".to_owned();
    for pending in [asked(), second] {
        assert_eq!(record(&mut db, &pending), Ok(()));
        let mark = FolderMark {
            device: 1,
            inode: pending.exchange,
            made_ns: None,
        };
        landing::record(&db, pending.exchange, &mark).unwrap();
        assert_eq!(
            landing::recorded(&db, pending.exchange).unwrap(),
            Some(mark)
        );
    }
}
