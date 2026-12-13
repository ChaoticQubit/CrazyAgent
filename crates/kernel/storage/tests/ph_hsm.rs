use kernel_storage::fs_home::home::{
    PendingHome, clear_pending, home, initialize, pending, record_pending, set_home,
};
use kernel_storage::fs_home::pick::{PICKS_MAX, PickKind, Picks};
use kernel_storage::fs_home::watch::plain_name;
use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};

const EXCHANGE: u64 = 17;
const PATH_BYTES_MAX: usize = 1024;
const REQUEST_BYTES_MAX: usize = 128;
const FOLDERS_BYTES_MAX: usize = 1024 * 1024;
const BOUND_NAME_BYTES: usize = 202;
const BOUND_NAMES: usize = (FOLDERS_BYTES_MAX - 1) / (BOUND_NAME_BYTES + 3);

fn store(path: &Path) -> Connection {
    let db = Connection::open(path.join("home-test.sqlite")).unwrap();
    initialize(&db).unwrap();
    db
}

fn move_to(root: &Path) -> PendingHome {
    PendingHome {
        request: "owner-request".into(),
        exchange: EXCHANGE,
        origin: root.join("origin"),
        target: root.join("target"),
        folders: vec!["second".into(), "first".into()],
    }
}

fn path_with_bytes(root: &Path, bytes: usize) -> PathBuf {
    let prefix = root.join("p").to_str().unwrap().len();
    root.join("p".repeat(bytes - prefix + 1))
}

fn invalid_paths(root: &Path) -> [PathBuf; 5] {
    let sep = std::path::MAIN_SEPARATOR;
    let parent = format!("{}{sep}parent{sep}..{sep}child", root.display());
    [
        path_with_bytes(root, PATH_BYTES_MAX + 1),
        PathBuf::new(),
        PathBuf::from("relative"),
        root.join("control\n"),
        PathBuf::from(parent),
    ]
}

fn commit_pending(db: &mut Connection, record: &PendingHome) {
    let tx = db.transaction().unwrap();
    record_pending(&tx, record).unwrap();
    tx.commit().unwrap();
}

fn record_refused(db: &mut Connection, record: &PendingHome, code: &str) {
    let tx = db.transaction().unwrap();
    assert_eq!(record_pending(&tx, record).unwrap_err().to_string(), code);
    tx.commit().unwrap();
    assert!(pending(db).unwrap().is_none());
}

fn assert_pending(db: &Connection, expected: &PendingHome) {
    let actual = pending(db).unwrap().unwrap();
    assert_eq!(actual.request, expected.request);
    assert_eq!(actual.exchange, expected.exchange);
    assert_eq!(actual.origin, expected.origin);
    assert_eq!(actual.target, expected.target);
    assert_eq!(actual.folders, expected.folders);
}

#[test]
fn home_unset_reads_none() {
    let dir = tempfile::tempdir().unwrap();
    let db = store(dir.path());
    initialize(&db).unwrap();
    assert_eq!(home(&db).unwrap(), None);
    assert!(pending(&db).unwrap().is_none());

    let uninitialized = Connection::open_in_memory().unwrap();
    assert!(home(&uninitialized).is_err());
    assert!(pending(&uninitialized).is_err());
}

#[test]
fn set_home_then_reopen_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let saved = dir.path().join("saved");
    let replacement = dir.path().join("replacement");
    let mut db = store(dir.path());
    let tx = db.transaction().unwrap();
    set_home(&tx, &saved).unwrap();
    tx.commit().unwrap();
    drop(db);

    let mut db = store(dir.path());
    assert_eq!(home(&db).unwrap().as_ref(), Some(&saved));
    let tx = db.transaction().unwrap();
    set_home(&tx, &replacement).unwrap();
    assert_eq!(home(&tx).unwrap(), Some(replacement));
    tx.rollback().unwrap();
    assert_eq!(home(&db).unwrap(), Some(saved));
}

#[test]
fn set_home_path_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    let saved = path_with_bytes(dir.path(), PATH_BYTES_MAX);
    let tx = db.transaction().unwrap();
    set_home(&tx, &saved).unwrap();
    tx.commit().unwrap();

    let tx = db.transaction().unwrap();
    for invalid in invalid_paths(dir.path()) {
        assert_eq!(
            set_home(&tx, &invalid).unwrap_err().to_string(),
            "projects_home_path_invalid"
        );
    }
    tx.commit().unwrap();
    assert_eq!(home(&db).unwrap(), Some(saved));
}

#[test]
fn pending_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    let record = move_to(dir.path());
    commit_pending(&mut db, &record);
    drop(db);

    assert_pending(&store(dir.path()), &record);
}

#[test]
fn record_pending_twice_refused_in_progress() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    let first = move_to(dir.path());
    commit_pending(&mut db, &first);
    let second = PendingHome {
        request: "second-request".into(),
        exchange: EXCHANGE + 1,
        origin: dir.path().join("another-origin"),
        target: dir.path().join("another-target"),
        folders: vec!["third".into()],
    };
    let tx = db.transaction().unwrap();
    for duplicate in [&first, &second] {
        assert_eq!(
            record_pending(&tx, duplicate).unwrap_err().to_string(),
            "home_move_in_progress"
        );
    }
    tx.commit().unwrap();
    assert_pending(&db, &first);
}

#[test]
fn record_pending_request_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    let mut record = move_to(dir.path());
    for request in [
        String::new(),
        format!("{}r", "é".repeat(REQUEST_BYTES_MAX / 2)),
    ] {
        record.request = request;
        record_refused(&mut db, &record, "home_move_request_invalid");
    }
    record.request = "é".repeat(REQUEST_BYTES_MAX / 2);
    commit_pending(&mut db, &record);
    assert_pending(&db, &record);
}

#[test]
fn record_pending_exchange_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    let mut record = move_to(dir.path());
    for exchange in [0, i64::MAX as u64 + 1] {
        record.exchange = exchange;
        record_refused(&mut db, &record, "home_move_exchange_invalid");
    }
    for exchange in [1, i64::MAX as u64] {
        record.exchange = exchange;
        commit_pending(&mut db, &record);
        assert_pending(&db, &record);
        let tx = db.transaction().unwrap();
        assert!(clear_pending(&tx, exchange).unwrap());
        tx.commit().unwrap();
    }
}

#[test]
fn record_pending_origin_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    let mut record = move_to(dir.path());
    for invalid in invalid_paths(dir.path()) {
        record.origin = invalid;
        record_refused(&mut db, &record, "home_move_origin_invalid");
    }
    record.origin = path_with_bytes(dir.path(), PATH_BYTES_MAX);
    commit_pending(&mut db, &record);
    assert_pending(&db, &record);
}

#[test]
fn record_pending_target_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    let mut record = move_to(dir.path());
    for invalid in invalid_paths(dir.path()) {
        record.target = invalid;
        record_refused(&mut db, &record, "home_move_target_invalid");
    }
    record.target = path_with_bytes(dir.path(), PATH_BYTES_MAX);
    commit_pending(&mut db, &record);
    assert_pending(&db, &record);
}

#[test]
fn record_pending_folders_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    let mut record = move_to(dir.path());
    record.folders = vec!["f".repeat(BOUND_NAME_BYTES); BOUND_NAMES];
    record.folders[0].push('f');
    assert_eq!(
        serde_json::to_vec(&record.folders).unwrap().len(),
        FOLDERS_BYTES_MAX + 1
    );
    assert!(record.folders.iter().all(|name| plain_name(name)));
    record_refused(&mut db, &record, "home_move_folders_invalid");

    record.folders.clear();
    commit_pending(&mut db, &record);
    assert_pending(&db, &record);
    let tx = db.transaction().unwrap();
    assert!(clear_pending(&tx, EXCHANGE).unwrap());
    tx.commit().unwrap();

    record.folders = vec!["f".repeat(BOUND_NAME_BYTES); BOUND_NAMES];
    assert_eq!(
        serde_json::to_vec(&record.folders).unwrap().len(),
        FOLDERS_BYTES_MAX
    );
    assert!(record.folders.iter().all(|name| plain_name(name)));
    commit_pending(&mut db, &record);
    assert_pending(&db, &record);
}

#[test]
fn clear_pending_matches_only_its_exchange() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    let record = move_to(dir.path());
    commit_pending(&mut db, &record);
    let tx = db.transaction().unwrap();
    assert!(!clear_pending(&tx, EXCHANGE + 1).unwrap());
    tx.commit().unwrap();
    assert_pending(&db, &record);
    drop(db);

    let mut db = store(dir.path());
    let tx = db.transaction().unwrap();
    let recovered = pending(&tx).unwrap().unwrap();
    assert!(clear_pending(&tx, recovered.exchange).unwrap());
    tx.commit().unwrap();
    drop(db);

    let mut db = store(dir.path());
    assert!(pending(&db).unwrap().is_none());
    let tx = db.transaction().unwrap();
    assert!(!clear_pending(&tx, EXCHANGE).unwrap());
    tx.commit().unwrap();
}

#[test]
fn mint_requires_committed_matching_pending() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    let other = store(dir.path());
    let picks = Picks::new();
    let refuse = |view: &Connection, exchange| {
        assert_eq!(
            picks
                .mint_home_target(view, exchange)
                .unwrap_err()
                .to_string(),
            "home_move_not_pending"
        );
        assert_eq!(picks.held(), 0);
    };
    refuse(&db, EXCHANGE);
    let tx = db.transaction().unwrap();
    record_pending(&tx, &move_to(dir.path())).unwrap();
    refuse(&tx, EXCHANGE);
    refuse(&other, EXCHANGE);
    tx.commit().unwrap();

    refuse(&db, EXCHANGE + 1);
    let tx = db.transaction().unwrap();
    assert!(clear_pending(&tx, EXCHANGE).unwrap());
    tx.commit().unwrap();
    refuse(&db, EXCHANGE);

    let uninitialized = Connection::open_in_memory().unwrap();
    assert_ne!(
        picks
            .mint_home_target(&uninitialized, EXCHANGE)
            .unwrap_err()
            .to_string(),
        "home_move_not_pending"
    );
    assert_eq!(picks.held(), 0);
}

#[test]
fn mint_uses_durable_target_for_projects_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    let record = move_to(dir.path());
    commit_pending(&mut db, &record);
    drop(db);

    let db = store(dir.path());
    let picks = Picks::new();
    let held = picks.mint_home_target(&db, EXCHANGE).unwrap();
    let id = held.id();
    for (plugin, exchange) in [("other-plugin", EXCHANGE), ("projects", EXCHANGE + 1)] {
        assert_eq!(
            picks
                .take(plugin, id, PickKind::HomeTarget, exchange)
                .unwrap_err()
                .code(),
            "fs_pick_refused"
        );
    }
    assert_eq!(
        picks
            .take("projects", id, PickKind::HomeTarget, EXCHANGE)
            .unwrap(),
        record.target
    );
    assert_eq!(
        picks
            .take("projects", id, PickKind::HomeTarget, EXCHANGE)
            .unwrap_err()
            .code(),
        "fs_pick_refused"
    );
    drop(held);
    assert_eq!(picks.held(), 0);

    let held = picks.mint_home_target(&db, EXCHANGE).unwrap();
    let id = held.id();
    drop(held);
    assert_eq!(
        picks
            .take("projects", id, PickKind::HomeTarget, EXCHANGE)
            .unwrap_err()
            .code(),
        "fs_pick_refused"
    );
}

#[test]
fn mint_home_target_full_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = store(dir.path());
    commit_pending(&mut db, &move_to(dir.path()));

    let picks = Picks::new();
    let mut held: Vec<_> = (0..PICKS_MAX)
        .map(|_| picks.mint_home_target(&db, EXCHANGE).unwrap())
        .collect();
    assert_eq!(
        picks
            .mint_home_target(&db, EXCHANGE)
            .unwrap_err()
            .to_string(),
        "fs_picks_full"
    );
    assert_eq!(picks.held(), PICKS_MAX);
    drop(held.pop().unwrap());
    let replacement = picks.mint_home_target(&db, EXCHANGE).unwrap();
    assert_eq!(picks.held(), PICKS_MAX);
    drop(replacement);
}

#[test]
fn caller_store_isolated_from_legacy() {
    let dir = tempfile::tempdir().unwrap();
    let legacy_file = dir.path().join("engine.db");
    let db = Connection::open(&legacy_file).unwrap();
    db.execute_batch(
        "CREATE TABLE projects_home (singleton INTEGER PRIMARY KEY, path TEXT);
         CREATE TABLE projects_home_move (
             singleton INTEGER PRIMARY KEY, request TEXT, exchange INTEGER,
             origin TEXT, target TEXT, folders TEXT
         );
         INSERT INTO projects_home VALUES (1, 'decoy-home');
         INSERT INTO projects_home_move VALUES (1, 'decoy-request', 7, 'from', 'to', '[]');",
    )
    .unwrap();
    drop(db);
    let original = fs::read(&legacy_file).unwrap();

    let mut db = store(dir.path());
    assert_eq!(home(&db).unwrap(), None);
    assert!(pending(&db).unwrap().is_none());

    let saved = dir.path().join("saved");
    let record = move_to(dir.path());
    let tx = db.transaction().unwrap();
    set_home(&tx, &saved).unwrap();
    record_pending(&tx, &record).unwrap();
    tx.commit().unwrap();
    drop(db);

    let db = store(dir.path());
    assert_eq!(home(&db).unwrap(), Some(saved));
    assert_pending(&db, &record);
    let legacy_tables: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_schema
             WHERE type = 'table' AND name IN ('projects_home', 'projects_home_move')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(legacy_tables, 0);
    drop(db);
    assert_eq!(fs::read(&legacy_file).unwrap(), original);
    let mut files: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort_unstable();
    assert_eq!(files, ["engine.db", "home-test.sqlite"]);
}
