use super::super::open;
use super::old::{everything, number, store_of, today};
use rusqlite::Connection;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

/// The build that kept a project's strategy in a table of its own.
const STRATEGY: &str = include_str!("old/731f169969.sql");

/// The build whose move tables held one record, and the first whose held one for each project.
const OLDER: [&str; 2] = [
    include_str!("old/ffb16aded5.sql"),
    include_str!("old/fc7f758363.sql"),
];

/// A state root whose store this build made and an older one then opened and wrote in. Inputs:
/// what this build held before, the older build's statements and what it wrote.
fn written_by_an_older_build(held: &str, build: &str, wrote: &str) -> TempDir {
    let root = tempfile::tempdir().unwrap();
    open(root.path()).unwrap().execute_batch(held).unwrap();
    let db = Connection::open(store_of(root.path())).unwrap();
    db.execute_batch(STRATEGY).unwrap();
    db.execute_batch(build).unwrap();
    db.execute_batch(wrote).unwrap();
    root
}

/// The first column of every row a query gives, as text joined by commas.
fn said(db: &Connection, query: &str) -> String {
    let sql = format!("SELECT coalesce(group_concat(said), '') FROM ({query})");
    db.query_row(&sql, [], |row| row.get(0)).unwrap()
}

fn copies(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root.join("backups")) else {
        return Vec::new();
    };
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    names.collect()
}

const OLD_TABLES: &str = "SELECT name AS said FROM sqlite_schema WHERE name IN (
    'model_project_strategy', 'fs_home_project_pending', 'fs_home_project_landing',
    'fs_home_project_end') ORDER BY name";

const MOVES: &str =
    "SELECT exchange || ' ' || project AS said FROM fs_home_project_moves ORDER BY exchange";

const MARKS: &str =
    "SELECT exchange || ' ' || inode AS said FROM fs_home_project_move_marks ORDER BY exchange";

#[test]
fn what_an_older_build_wrote_after_the_change_is_carried_after_a_copy() {
    for build in OLDER {
        let root = written_by_an_older_build(
            "",
            build,
            "INSERT INTO model_project_strategy VALUES ('p1', 'round_robin');
             INSERT INTO fs_home_project_pending (request, exchange, project, origin, target, mode)
                 VALUES ('move-70', 70, 'p7', '/o/p7', '/h/p7', 'move');
             INSERT INTO fs_home_project_landing (exchange, device, inode, made_ns)
                 VALUES (70, 5, 6, 7);
             INSERT INTO fs_home_project_end VALUES (1, 'p6', 'projects_move_stopped', 60);",
        );
        let held = everything(&Connection::open(store_of(root.path())).unwrap());
        let db = open(root.path()).unwrap();
        assert_eq!(said(&db, OLD_TABLES), "");
        assert_eq!(said(&db, MOVES), "70 p7");
        assert_eq!(said(&db, MARKS), "70 6");
        let ends = "SELECT project || at_ms AS said FROM fs_home_project_ends";
        assert_eq!(said(&db, ends), "p660");
        let strategy = "SELECT value AS said FROM model_settings
                        WHERE key = 'project_strategy:p1'";
        assert_eq!(said(&db, strategy), "round_robin");
        assert_eq!(number(&db), today());
        let names = copies(root.path());
        assert!(
            names.len() == 1 && names[0].ends_with("-v1.db"),
            "{names:?}"
        );
        let copy = Connection::open(root.path().join("backups").join(&names[0])).unwrap();
        assert_eq!(everything(&copy), held);
    }
}

#[test]
fn of_two_rows_about_one_project_the_later_one_stands() {
    let root = written_by_an_older_build(
        "INSERT INTO model_settings VALUES ('project_strategy:p1', 'manual_rank');
         INSERT INTO fs_home_project_ends VALUES ('p6', NULL, 99);",
        OLDER[0],
        "INSERT INTO model_project_strategy VALUES ('p1', 'round_robin');
         INSERT INTO fs_home_project_end VALUES (1, 'p6', 'projects_move_stopped', 60);",
    );
    let ends = "SELECT coalesce(code, 'done') || at_ms AS said FROM fs_home_project_ends";
    let strategy = "SELECT value AS said FROM model_settings";
    let db = open(root.path()).unwrap();
    assert_eq!(said(&db, ends), "done99");
    assert_eq!(said(&db, strategy), "round_robin");
    db.execute_batch(OLDER[0]).unwrap();
    db.execute_batch(
        "INSERT INTO fs_home_project_end VALUES (1, 'p6', 'projects_move_stopped', 120);",
    )
    .unwrap();
    drop(db);
    let db = open(root.path()).unwrap();
    assert_eq!(said(&db, ends), "projects_move_stopped120");
}

#[test]
fn a_second_open_move_of_a_project_waits_in_its_old_table_until_the_first_is_over() {
    for build in OLDER {
        let root = written_by_an_older_build(
            "INSERT INTO fs_home_project_moves VALUES (50, 'move-50', 'p7', '/a', '/b', 'move');
             INSERT INTO fs_home_project_move_marks VALUES (50, 1, 2, NULL);",
            build,
            "INSERT INTO fs_home_project_pending (request, exchange, project, origin, target, mode)
                 VALUES ('move-70', 70, 'p7', '/o/p7', '/h/p7', 'move');
             INSERT INTO fs_home_project_landing (exchange, device, inode, made_ns)
                 VALUES (70, 5, 6, 7);",
        );
        let waiting = "SELECT exchange || ' ' || project AS said FROM fs_home_project_pending";
        for _ in 0..3 {
            let db = open(root.path()).unwrap();
            assert_eq!(said(&db, MOVES), "50 p7");
            assert_eq!(said(&db, MARKS), "50 2");
            assert_eq!(said(&db, waiting), "70 p7");
        }
        assert_eq!(copies(root.path()), Vec::<String>::new());
        let db = open(root.path()).unwrap();
        db.execute_batch(
            "DELETE FROM fs_home_project_moves; DELETE FROM fs_home_project_move_marks",
        )
        .unwrap();
        drop(db);
        let db = open(root.path()).unwrap();
        assert_eq!(said(&db, MOVES), "70 p7");
        assert_eq!(said(&db, MARKS), "70 6");
        assert_eq!(said(&db, OLD_TABLES), "");
    }
}

#[test]
fn a_move_that_differs_is_not_dropped_beside_rows_that_are_carried() {
    let root = written_by_an_older_build(
        "INSERT INTO fs_home_project_moves VALUES (50, 'move-50', 'p7', '/a', '/b', 'move');",
        OLDER[0],
        "INSERT INTO fs_home_project_pending (request, exchange, project, origin, target, mode)
             VALUES ('move-50', 50, 'p7', '/x', '/b', 'move');
         INSERT INTO fs_home_project_end VALUES (1, 'p6', 'projects_move_stopped', 60);",
    );
    let db = open(root.path()).unwrap();
    let waiting = "SELECT origin AS said FROM fs_home_project_pending";
    assert_eq!(said(&db, waiting), "/x");
}

#[test]
fn a_waiting_move_that_differs_from_the_one_on_record_in_any_column_stays() {
    for (origin, target, mode) in [
        ("/x", "/b", "move"),
        ("/a", "/x", "move"),
        ("/a", "/b", "copy"),
    ] {
        let root = written_by_an_older_build(
            "INSERT INTO fs_home_project_moves VALUES (50, 'move-50', 'p7', '/a', '/b', 'move');",
            OLDER[0],
            &format!(
                "INSERT INTO fs_home_project_pending
                     (request, exchange, project, origin, target, mode)
                     VALUES ('move-50', 50, 'p7', '{origin}', '{target}', '{mode}');"
            ),
        );
        let db = open(root.path()).unwrap();
        let waiting = "SELECT origin || ' ' || target || ' ' || mode AS said
                       FROM fs_home_project_pending";
        assert_eq!(said(&db, waiting), format!("{origin} {target} {mode}"));
    }
}

#[test]
fn old_tables_an_older_build_left_empty_cost_no_copy() {
    for build in OLDER {
        let root = written_by_an_older_build("", build, "");
        drop(open(root.path()).unwrap());
        assert_eq!(copies(root.path()), Vec::<String>::new());
    }
}
