use super::super::{open, open_by, reader, refused, steps, steps::Step};
use kernel_common::names::ENGINE_DATABASE;
use rusqlite::types::Value;
use rusqlite::{Connection, Transaction};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// The statements earlier builds made their stores with, by the commit each is of.
const BUILDS: [(&str, &str); 6] = [
    ("731f169969", include_str!("old/731f169969.sql")),
    ("a773b2ab9e", include_str!("old/a773b2ab9e.sql")),
    ("ffb16aded5", include_str!("old/ffb16aded5.sql")),
    ("fc7f758363", include_str!("old/fc7f758363.sql")),
    ("d91ab6fa97", include_str!("old/d91ab6fa97.sql")),
    ("8a4a4b8893", steps::SHAPE_1),
];

/// One row for each table a build may have, as the statement that puts it there.
const ROWS: [(&str, &str); 37] = [
    ("state", "UPDATE state SET revision = 41"),
    (
        "events",
        "INSERT INTO events VALUES (41, '{\"revision\":41}')",
    ),
    (
        "state_log",
        "INSERT INTO state_log VALUES (9, 41, 'plugins', 'plugin.a', 1, 5, x'7b7d')",
    ),
    (
        "plugin_records",
        "INSERT INTO plugin_records VALUES ('projects', 'project:p1', x'01ff', 9)",
    ),
    (
        "plugin_emit_minutes",
        "INSERT INTO plugin_emit_minutes VALUES ('projects', 7, 3)",
    ),
    (
        "plugin_events_keep_settings",
        "INSERT INTO plugin_events_keep_settings VALUES (1, 30)",
    ),
    (
        "plugin_events_swept",
        "INSERT INTO plugin_events_swept VALUES (1, 8, 1)",
    ),
    (
        "plugin_cursors",
        "INSERT INTO plugin_cursors VALUES ('workflow', 'agents', 6, 2)",
    ),
    (
        "questions",
        "INSERT INTO questions VALUES (4, 'p1', 'k', 'agent', 'Which?', 'text', '[]', NULL, NULL, 'pending', 1, NULL, 5, NULL, NULL)",
    ),
    (
        "fs_home_saved",
        "INSERT INTO fs_home_saved VALUES (1, '/home/projects')",
    ),
    (
        "fs_home_pending",
        "INSERT INTO fs_home_pending VALUES (1, 'r', 3, '/a', '/b', '[]')",
    ),
    (
        "fs_home_places",
        "INSERT INTO fs_home_places VALUES ('kept', '/elsewhere/kept')",
    ),
    (
        "fs_home_project_moves",
        "INSERT INTO fs_home_project_moves VALUES (90, 'move-90', 'p9', '/o/p9', '/h/p9', 'copy')",
    ),
    (
        "fs_home_project_move_marks",
        "INSERT INTO fs_home_project_move_marks VALUES (90, 1, 2, NULL)",
    ),
    (
        "fs_home_project_move_homes",
        "INSERT INTO fs_home_project_move_homes VALUES (90, 1, 3, 4)",
    ),
    (
        "fs_home_project_ends",
        "INSERT INTO fs_home_project_ends VALUES ('p8', 'projects_move_failed', 80)",
    ),
    (
        "model_accounts",
        "INSERT INTO model_accounts(seq, provider, method, name, model, keyed) VALUES (2, 'openai', 'key', 'Mine', 'm', 1)",
    ),
    (
        "model_pools",
        "INSERT INTO model_pools(id, name) VALUES ('pool', 'Pool')",
    ),
    (
        "model_pool_members",
        "INSERT INTO model_pool_members VALUES ('pool', 0, 2)",
    ),
    (
        "model_pool_projects",
        "INSERT INTO model_pool_projects VALUES ('pool', 'p1')",
    ),
    (
        "model_first_pool",
        "INSERT INTO model_first_pool VALUES (1)",
    ),
    (
        "model_signed_out",
        "INSERT INTO model_signed_out VALUES (2)",
    ),
    (
        "model_settings",
        "INSERT INTO model_settings VALUES ('app_strategy', 'manual_rank')",
    ),
    (
        "model_usage",
        "INSERT INTO model_usage VALUES (2, 3600000, 'p1', 'm', 1, 2, 3, 4, 5)",
    ),
    (
        "model_limit_polls",
        "INSERT INTO model_limit_polls VALUES (2, 0.5, 6, 0.25, 7, NULL)",
    ),
    (
        "model_limit_reads",
        "INSERT INTO model_limit_reads VALUES (2, 1, 2, 3, 4)",
    ),
    (
        "model_reset_counts",
        "INSERT INTO model_reset_counts VALUES (2, 3, 4, 5)",
    ),
    (
        "model_reset_spends",
        "INSERT INTO model_reset_spends(id, account, key, origin, state, tries, requested_ms, sent_ms) VALUES (6, 2, 'key-6', 'one_click', 'unknown', 1, 10, 11)",
    ),
    (
        "model_key_steps",
        "INSERT INTO model_key_steps VALUES (2, 'save')",
    ),
    (
        "model_usage_seen",
        "INSERT INTO model_usage_seen VALUES (2, 's', 'i', 1, 2, 3, 4, 5)",
    ),
    (
        "app_plugin_trust",
        "INSERT INTO app_plugin_trust VALUES ('mine', '0123456789012345678901234567890123456789012345678901234567890123', '[]', 5)",
    ),
    (
        "app_plugin_state",
        "INSERT INTO app_plugin_state VALUES ('workflow', 0)",
    ),
    (
        "app_plugin_secrets",
        "INSERT INTO app_plugin_secrets VALUES ('mine', 'token', 'key', 'ref')",
    ),
    (
        "model_project_strategy",
        "INSERT INTO model_project_strategy VALUES ('p1', 'round_robin')",
    ),
    (
        "fs_home_project_pending",
        "INSERT INTO fs_home_project_pending (request, exchange, project, origin, target, mode) VALUES ('move-70', 70, 'p7', '/o/p7', '/h/p7', 'move')",
    ),
    (
        "fs_home_project_landing",
        "INSERT INTO fs_home_project_landing (exchange, device, inode, made_ns) VALUES (70, -5, 6, 7)",
    ),
    (
        "fs_home_project_end",
        "INSERT INTO fs_home_project_end VALUES (1, 'p6', 'projects_move_stopped', 60)",
    ),
];

/// Every row of a table, each column as SQLite holds it.
pub(super) type Held = Vec<Vec<Value>>;

/// The columns of a table, in order. Inputs: the store and the table. Output: their names.
fn columns(db: &Connection, table: &str) -> Vec<String> {
    let mut statement = db
        .prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")
        .unwrap();
    let names = statement.query_map([table], |row| row.get(0)).unwrap();
    names.collect::<Result<_, _>>().unwrap()
}

/// Every row of some columns of a table. Inputs: the store, the table and the columns.
/// Output: the rows.
fn rows(db: &Connection, table: &str, columns: &[String]) -> Held {
    let sql = format!("SELECT {} FROM {table} ORDER BY 1", columns.join(", "));
    let mut statement = db.prepare(&sql).unwrap();
    let width = columns.len();
    let rows = statement
        .query_map([], |row| (0..width).map(|at| row.get(at)).collect())
        .unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

/// The names of the tables a store holds. Input: the store. Output: the names.
fn tables(db: &Connection) -> Vec<String> {
    let held = super::tables(db).into_iter();
    held.filter(|name| !name.starts_with("sqlite_")).collect()
}

/// Everything a store holds: each table with its columns and its rows. Input: the store.
/// Output: it.
pub(super) fn everything(db: &Connection) -> BTreeMap<String, (Vec<String>, Held)> {
    let names = tables(db).into_iter();
    names
        .map(|name| {
            let columns = columns(db, &name);
            let rows = rows(db, &name, &columns);
            (name, (columns, rows))
        })
        .collect()
}

/// Runs builds' statements in a state root's store as their opens did, in a write-ahead log,
/// and puts one row in every table. Inputs: the root and the statements. Output: the store,
/// open.
pub(super) fn made_by(root: &Path, builds: &[&str]) -> Connection {
    let db = Connection::open(root.join(ENGINE_DATABASE)).unwrap();
    db.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))
        .unwrap();
    for build in builds {
        db.execute_batch(build).unwrap();
    }
    for table in tables(&db) {
        let (_, row) = ROWS
            .iter()
            .find(|(name, _)| *name == table)
            .unwrap_or_else(|| panic!("no row is written for {table}"));
        db.execute(row, []).unwrap();
    }
    db
}

/// A state root whose store the builds of these statements made, closed. Input: the
/// statements. Output: the root.
pub(super) fn old_store(builds: &[&str]) -> TempDir {
    let root = tempfile::tempdir().unwrap();
    drop(made_by(root.path(), builds));
    root
}

/// The bytes of the store and of its write-ahead log, so a row sees any change of either.
/// Input: the root. Output: both.
pub(super) fn bytes(root: &Path) -> [Option<Vec<u8>>; 2] {
    ["", "-wal"].map(|end| std::fs::read(root.join(format!("{ENGINE_DATABASE}{end}"))).ok())
}

/// This build's version.
pub(super) fn today() -> i64 {
    steps::newest(steps::STEPS)
}

/// The steps of a build one version after this one. Input: what its own step does.
pub(super) fn and_then(run: fn(&Transaction<'_>) -> rusqlite::Result<()>) -> Vec<Step> {
    let mut steps = steps::STEPS.to_vec();
    steps.push(Step {
        to: today() + 1,
        run,
    });
    steps
}

/// The version a store says it is at.
pub(super) fn number(db: &Connection) -> i64 {
    db.query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap()
}

pub(super) fn store_of(root: &Path) -> PathBuf {
    root.join(ENGINE_DATABASE)
}

/// Checks that a store holds every row another held, column by column, for the tables both
/// have. Inputs: the store and what the other held.
#[track_caller]
pub(super) fn keeps(db: &Connection, held: &BTreeMap<String, (Vec<String>, Held)>) {
    let now = tables(db);
    for (name, (columns, before)) in held {
        if now.contains(name) {
            let after = rows(db, name, columns);
            for row in before {
                assert!(after.contains(row), "{name} lost {row:?}, holds {after:?}");
            }
        }
    }
}

#[test]
fn a_store_of_today_with_no_number_gets_one_and_keeps_every_row() {
    let root = old_store(&[steps::SHAPE_1]);
    let held = everything(&Connection::open(store_of(root.path())).unwrap());
    let db = open(root.path()).unwrap();
    assert_eq!(number(&db), today());
    keeps(&db, &held);
}

#[test]
fn a_new_store_has_this_builds_number() {
    let root = tempfile::tempdir().unwrap();
    let db = open(root.path()).unwrap();
    assert_eq!(number(&db), today());
}

#[test]
fn a_store_that_lacks_the_later_tables_gets_them_beside_its_rows() {
    let root = tempfile::tempdir().unwrap();
    let old = made_by(root.path(), &[steps::SHAPE_1]);
    old.execute_batch("DROP TABLE questions; DROP TABLE state_log; DROP TABLE fs_home_places;")
        .unwrap();
    let held = everything(&old);
    drop(old);
    let db = open(root.path()).unwrap();
    keeps(&db, &held);
    for later in ["questions", "state_log", "fs_home_places"] {
        assert!(tables(&db).iter().any(|name| name == later), "{later}");
    }
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

/// Checks that a store holds what the rows of the old tables became. Inputs: the store and
/// what it held before.
#[track_caller]
fn carries(db: &Connection, held: &BTreeMap<String, (Vec<String>, Held)>) {
    let moved = [Value::Integer(70)]
        .into_iter()
        .chain(["move-70", "p7", "/o/p7", "/h/p7", "move"].map(text));
    let carried = [
        (
            "model_project_strategy",
            "model_settings",
            vec![text("project_strategy:p1"), text("round_robin")],
        ),
        (
            "fs_home_project_pending",
            "fs_home_project_moves",
            moved.collect(),
        ),
        (
            "fs_home_project_landing",
            "fs_home_project_move_marks",
            [70, -5, 6, 7].map(Value::Integer).to_vec(),
        ),
        (
            "fs_home_project_end",
            "fs_home_project_ends",
            vec![
                text("p6"),
                text("projects_move_stopped"),
                Value::Integer(60),
            ],
        ),
    ];
    for (old, new, row) in carried {
        assert!(!tables(db).iter().any(|name| name == old), "{old} stayed");
        if held.contains_key(old) {
            let now = rows(db, new, &columns(db, new));
            assert!(now.contains(&row), "{new} lacks the row of {old}: {now:?}");
        }
    }
}

/// Opens a store that some builds made and checks that it is one of today's with every row,
/// and stays so. Inputs: the last of the builds and each one's statements.
#[track_caller]
fn upgrades(last: &str, builds: &[&str]) {
    let root = old_store(builds);
    let held = everything(&Connection::open(store_of(root.path())).unwrap());
    let db = open(root.path()).unwrap_or_else(|refusal| panic!("{last}: {refusal}"));
    assert_eq!(number(&db), today(), "{last}");
    keeps(&db, &held);
    carries(&db, &held);
    db.prepare("SELECT pool, window_ms FROM model_reset_spends")
        .unwrap_or_else(|error| panic!("{last}: {error}"));
    let after = everything(&db);
    drop(db);
    assert_eq!(everything(&open(root.path()).unwrap()), after, "{last}");
}

#[test]
fn a_store_of_each_earlier_table_text_keeps_every_row() {
    for (commit, build) in BUILDS {
        upgrades(commit, &[build]);
    }
}

#[test]
fn a_store_that_several_earlier_builds_had_open_keeps_every_row() {
    for until in 2..=BUILDS.len() {
        let builds: Vec<_> = BUILDS[..until].iter().map(|(_, build)| *build).collect();
        upgrades(BUILDS[until - 1].0, &builds);
    }
}

#[test]
fn a_store_first_made_with_moves_keyed_by_exchange_and_opened_by_later_builds_keeps_every_row() {
    let [exchange, later, last] = ["fc7f758363", "d91ab6fa97", "8a4a4b8893"].map(|commit| {
        let (_, build) = BUILDS.iter().find(|(name, _)| *name == commit).unwrap();
        *build
    });
    upgrades("fc7f758363 then later builds", &[exchange, later, last]);
}

#[test]
fn what_a_later_build_wrote_about_a_project_stands() {
    let root = old_store(&BUILDS.map(|(_, build)| build));
    let db = Connection::open(store_of(root.path())).unwrap();
    db.execute_batch(
        "INSERT INTO fs_home_project_moves VALUES (95, 'move-95', 'p7', '/n/p7', '/h/p7', 'move');
         INSERT INTO fs_home_project_ends VALUES ('p6', NULL, 99);
         INSERT INTO model_settings VALUES ('project_strategy:p1', 'manual_rank');",
    )
    .unwrap();
    drop(db);
    let db = open(root.path()).unwrap();
    let one = |sql: &str| -> i64 { db.query_row(sql, [], |row| row.get(0)).unwrap() };
    let moved = one("SELECT max(exchange) FROM fs_home_project_moves WHERE project = 'p7'");
    let marks = one("SELECT count(*) FROM fs_home_project_move_marks WHERE exchange = 70");
    let waiting = one("SELECT count(*) FROM fs_home_project_pending WHERE exchange = 70");
    let ended = one("SELECT at_ms FROM fs_home_project_ends WHERE project = 'p6'");
    let older = one("SELECT count(*) FROM model_settings WHERE value = 'round_robin'");
    assert_eq!((moved, marks, waiting, ended, older), (95, 0, 1, 99, 0));
}

#[test]
fn a_reader_reads_an_old_store_that_kept_another_journal_once_it_is_open() {
    let root = old_store(&[steps::SHAPE_1]);
    let db = Connection::open(store_of(root.path())).unwrap();
    db.query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()))
        .unwrap();
    drop(db);
    let _writer = open(root.path()).unwrap();
    assert_eq!(number(&reader(root.path()).unwrap()), today());
}

/// Opens a store that is refused and checks that no byte of it changed. Inputs: the root and
/// the code.
#[track_caller]
fn refuses(root: &Path, code: &str) {
    let before = bytes(root);
    let refusal = open(root).map(drop).unwrap_err();
    assert_eq!(refusal, refused(code));
    assert_eq!(bytes(root), before, "{code} changed the store");
}

#[test]
fn a_store_of_a_newer_build_is_refused_before_any_write() {
    let root = old_store(&[steps::SHAPE_1]);
    let db = Connection::open(store_of(root.path())).unwrap();
    let newer = today() + 1;
    db.query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()))
        .unwrap();
    db.pragma_update(None, "user_version", newer).unwrap();
    drop(db);
    refuses(root.path(), "host_store_newer");
}

/// The files a killed host leaves: the store with its write-ahead log not moved in. Inputs:
/// the root and the last change it made. Output: a root that holds a copy of both.
fn left_by_a_kill(root: &Path, change: &str) -> TempDir {
    let db = Connection::open(store_of(root)).unwrap();
    db.execute_batch(change).unwrap();
    let copy = tempfile::tempdir().unwrap();
    for end in ["", "-wal"] {
        let name = format!("{ENGINE_DATABASE}{end}");
        std::fs::copy(root.join(&name), copy.path().join(&name)).unwrap();
    }
    copy
}

#[test]
fn a_newer_store_whose_host_was_killed_keeps_its_log_as_it_was() {
    let root = old_store(&[steps::SHAPE_1]);
    let left = left_by_a_kill(root.path(), "PRAGMA user_version = 99;");
    assert!(
        bytes(left.path())[1]
            .as_ref()
            .is_some_and(|log| !log.is_empty())
    );
    refuses(left.path(), "host_store_newer");
}

#[test]
fn a_store_no_build_made_is_refused_and_left_as_it_is() {
    for foreign in [
        "CREATE TABLE notes (body TEXT); INSERT INTO notes VALUES ('mine');",
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);",
    ] {
        let root = tempfile::tempdir().unwrap();
        let db = Connection::open(store_of(root.path())).unwrap();
        db.execute_batch(foreign).unwrap();
        drop(db);
        refuses(root.path(), "host_store_unknown");
    }
    let root = old_store(&[steps::SHAPE_1]);
    let db = Connection::open(store_of(root.path())).unwrap();
    db.execute_batch("ALTER TABLE model_pools ADD COLUMN colour TEXT;")
        .unwrap();
    drop(db);
    refuses(root.path(), "host_store_unknown");
    let db = Connection::open(store_of(root.path())).unwrap();
    db.pragma_update(None, "user_version", -3).unwrap();
    drop(db);
    refuses(root.path(), "host_store_unknown");
}

#[test]
fn a_damaged_store_is_refused_and_left_as_it_is() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(store_of(root.path()), [0x5a; 8192]).unwrap();
    refuses(root.path(), "host_store_damaged");
}

#[test]
fn a_store_another_connection_holds_is_refused_and_left_as_it_is() {
    let root = old_store(&[steps::SHAPE_1]);
    let holder = Connection::open(store_of(root.path())).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    refuses(root.path(), "host_store_held");
    holder.execute_batch("ROLLBACK").unwrap();
    drop(holder);
    assert_eq!(number(&open(root.path()).unwrap()), today());
}

#[test]
fn an_up_to_date_store_opens_while_another_connection_writes() {
    let root = tempfile::tempdir().unwrap();
    let writer = open(root.path()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    open(root.path()).expect("an open that changes nothing waits for no writer");
}

#[cfg(unix)]
#[test]
fn a_link_in_place_of_the_store_is_refused_and_not_followed() {
    let elsewhere = old_store(&[steps::SHAPE_1]);
    let root = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(store_of(elsewhere.path()), store_of(root.path())).unwrap();
    let before = bytes(elsewhere.path());
    refuses(root.path(), "host_store_linked");
    assert_eq!(bytes(elsewhere.path()), before);
    let nowhere = tempfile::tempdir().unwrap();
    let missing = nowhere.path().join("missing.db");
    std::os::unix::fs::symlink(&missing, store_of(nowhere.path())).unwrap();
    refuses(nowhere.path(), "host_store_linked");
    assert!(!missing.exists(), "the link's file was made");
}

/// A step that changes rows and then fails as SQLite does on a full disk.
fn fills_the_disk(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM model_accounts", [])?;
    let pages: i64 = tx.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    tx.query_row(&format!("PRAGMA max_page_count = {pages}"), [], |_| Ok(()))?;
    tx.execute_batch(
        "CREATE TABLE big (body BLOB);
         INSERT INTO big VALUES (zeroblob(4000000));",
    )
}

#[test]
fn a_step_that_finds_the_disk_full_leaves_the_store_as_it_was() {
    let root = old_store(&[steps::SHAPE_1]);
    let held = everything(&Connection::open(store_of(root.path())).unwrap());
    let full = and_then(fills_the_disk);
    let refusal = open_by(root.path(), &full).map(drop).unwrap_err();
    assert_eq!(refusal, refused("host_store_upgrade"));
    let db = Connection::open(store_of(root.path())).unwrap();
    assert_eq!(number(&db), 0, "a step before the failed one stayed");
    assert_eq!(everything(&db), held);
}

/// A step that looks at its own store through a reader while its change is half done.
fn is_read_half_way(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute("UPDATE state SET revision = 100", [])?;
    let root = Path::new(tx.path().expect("a store on the disk")).parent();
    let seen = reader(root.expect("its state root")).expect("a reader");
    let revision: i64 = seen.query_row("SELECT revision FROM state", [], |row| row.get(0))?;
    assert_eq!((number(&seen), revision), (0, 41));
    Ok(())
}

#[test]
fn a_reader_sees_the_store_before_a_change_or_after_it() {
    let root = old_store(&[steps::SHAPE_1]);
    let steps = and_then(is_read_half_way);
    drop(open_by(root.path(), &steps).unwrap());
    let seen = reader(root.path()).unwrap();
    let revision: i64 = seen
        .query_row("SELECT revision FROM state", [], |row| row.get(0))
        .unwrap();
    assert_eq!((number(&seen), revision), (today() + 1, 100));
}

#[test]
fn two_opens_at_once_change_an_old_store_once() {
    let root = old_store(&[steps::SHAPE_1]);
    let once = and_then(|tx| {
        tx.execute("UPDATE state SET revision = revision + 1", [])
            .map(drop)
    });
    let opened = std::thread::scope(|all| {
        let opens: Vec<_> = (0..4)
            .map(|_| all.spawn(|| open_by(root.path(), &once).map(drop)))
            .collect();
        opens
            .into_iter()
            .map(|one| one.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(opened.iter().any(Result::is_ok), "{opened:?}");
    assert!(
        opened
            .iter()
            .all(|one| one.is_ok() || *one == Err(refused("host_store_held"))),
        "{opened:?}"
    );
    let db = Connection::open(store_of(root.path())).unwrap();
    let revision: i64 = db
        .query_row("SELECT revision FROM state", [], |row| row.get(0))
        .unwrap();
    assert_eq!((number(&db), revision), (today() + 1, 42));
}
