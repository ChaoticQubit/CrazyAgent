use crate::agents::now_ms;
use crate::config::resolve_config_bytes;
use crate::engine::EngineError;
use crate::perf_kit::{Row, SAMPLES, SAMPLES_MIN, line_ns, time};
use crate::protocol::{ClientId, Cursor, Event, Outcome, RequestId};
use crate::storage::migrations::{
    BACKUP_FAILURE_FILE, Step, backup, backup_failed, backup_failure, backup_time, check, prune,
    recorded, restore, schema, stamp, upgrade,
};
use crate::storage::{events, persist_event_ids};
use rusqlite::{Connection, OpenFlags, Transaction};
use std::hint::black_box;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BATCH: usize = 1000;
const READ_BATCH: usize = 10;
const WRITE_BATCH: usize = 1;
const HEAVY_SAMPLES: usize = 40;
const BACKUP_NAME: &str = "9-to-10-20261124T082500123Z";
const STAMP: &str = "20261124T082500123Z";
const AT_MS: u64 = 1_795_508_700_123;
const BACKUP_FAILED_CODE: &str = "storage_backup_failed";
const OLDER: [&str; 4] = ["7-to-8", "8-to-9", "9-to-10", "10-to-11"];
const PINNED_VERSIONS: &str = "11-to-12";
const LOGGED: u64 = 1001;
const EVENTS_KEPT: u64 = 128;
const CATCH_UP: u64 = 100;
const REQUEST: &str = "perf-request-0001";
const CLIENT: &str = "perf-client";

/// The write the checkpoint row commits before each call, outside the timed span, so the
/// WAL holds one changed page as after an owner delete. The 2.5 row runs the same text.
const WAL_WRITE: &str =
    "UPDATE events SET body = body WHERE cursor = (SELECT MAX(cursor) FROM events)";

/// The sized engine.db both builds time: 4,096 rows of 256 bytes, about 1.1 MiB. The same
/// bytes are in the 2.5 perf file.
const FIXTURE_SQL: &str = "CREATE TABLE fixture (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 4096)
INSERT INTO fixture SELECT i, printf('%0256d', i) FROM n;";
const FIXTURE_ROWS: i64 = 4096;
const NEWEST: i64 = 12;
const PINNED_FROM: i64 = 11;

/// One storage row at layer 1, under the 2.5 call's name. Inputs: the dotted call name and
/// the calls each sample batches. Output: the row.
fn row(name: &'static str, batch: usize) -> Row {
    Row {
        layer: 1,
        module: "storage",
        name,
        batch,
    }
}

/// The time the rows format: 2026-11-24 08:25:00.123 UTC. Output: the time.
fn at() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(AT_MS)
}

/// The nanoseconds since a start. Input: the start. Output: the span.
fn nanos(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_nanos()).expect("span fits u64")
}

/// Times a call whose fixture each sample sets up again: `one` sets it up, times one call
/// and returns that span, a tenth of the samples running first as warm-up. Prints the PERF
/// line in nanoseconds, so a pair near 10 us prints in one unit on both builds. Inputs: the row (batch 1), the samples and the sample. Output: none.
fn sampled(row: &Row, samples: usize, mut one: impl FnMut() -> u64) {
    assert!(samples >= SAMPLES_MIN);
    assert_eq!(row.batch, 1);
    for _ in 0..samples / 10 {
        one();
    }
    let mut spans: Vec<u64> = (0..samples).map(|_| one()).collect();
    assert_eq!(spans.len(), samples);
    spans.sort_unstable();
    println!("{}", line_ns(row, &spans));
}

/// Times the 2.4.4 code that did the job of each storage call with no I/O, under the 2.5
/// call's row name, with the same inputs and batch, after checking each answer once. The
/// error row builds 2.4.4's backup error, the twin of the 2.5 restore error. Prints one
/// PERF line per call.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn storage_pure_calls() {
    assert_eq!(backup_time(BACKUP_NAME), Some(STAMP));
    assert_eq!(stamp(at()).expect("stamp"), STAMP);
    assert!(now_ms() > AT_MS - 86_400_000 * 365);
    time(&row("migrations.backup_time", BATCH), SAMPLES, || {
        black_box(backup_time(black_box(BACKUP_NAME)));
    });
    time(&row("migrations.stamp", BATCH), SAMPLES, || {
        let _ = black_box(stamp(black_box(at())));
    });
    time(&row("restore.restore_failed", BATCH), SAMPLES, || {
        black_box(backup_failed(black_box("copy changed")));
    });
    time(&row("state_log.Clock.now_ms", BATCH), SAMPLES, || {
        black_box(now_ms());
    });
}

/// Makes a private folder. Input: the path. Output: none; a failure panics.
fn private_folder(path: &Path) {
    std::fs::create_dir(path).expect("folder");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).expect("mode");
}

/// Writes a private file. Inputs: the path and its bytes. Output: none; a failure panics.
fn private_text(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("file");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).expect("mode");
}

/// The engine root the 2.5 root rows read, as 2.4.4 can hold it: a private `backups` folder
/// with four older dated backups and the newest a day old, and a backup failure record.
/// Input: the temp folder. Output: the root and the newest backup's folder.
fn engine_root(temp: &Path) -> (PathBuf, PathBuf) {
    let root = temp.join("engine");
    private_folder(&root);
    let backups = root.join("backups");
    private_folder(&backups);
    for (days, versions) in OLDER.iter().enumerate() {
        let taken = at() - Duration::from_secs(86_400 * (40 - days as u64));
        private_folder(&backups.join(format!("{versions}-{}", stamp(taken).expect("stamp"))));
    }
    let taken = at() - Duration::from_secs(86_400);
    let newest = backups.join(format!(
        "{PINNED_VERSIONS}-{}",
        stamp(taken).expect("stamp")
    ));
    private_folder(&newest);
    private_text(
        &root.join(BACKUP_FAILURE_FILE),
        BACKUP_FAILED_CODE.as_bytes(),
    );
    (root, newest)
}

/// Times the 2.4.4 code that did the job of each engine-root file read. `backups_in` is
/// stood in by `prune` with the newest backup made, so it lists, reads each time, checks
/// each folder and sorts, and deletes nothing. 2.4.4 kept no restore record, so the record
/// rows have no twin. Prints one PERF line per call.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn storage_root_file_calls() {
    let temp = tempfile::tempdir().expect("temp");
    let (root, newest) = engine_root(temp.path());
    let backups = root.join("backups");
    let path = root.join("engine.db");
    assert_eq!(backup_failure(&root), Some(BACKUP_FAILED_CODE));
    prune(&backups, &newest).expect("prune");
    assert_eq!(
        std::fs::read_dir(&backups).expect("list").count(),
        OLDER.len() + 1
    );
    let _ = recorded(&path, Err(backup_failed("copy changed")));
    assert_eq!(backup_failure(&root), Some(BACKUP_FAILED_CODE));

    time(
        &row("migrations.backup_failure", READ_BATCH),
        SAMPLES,
        || {
            black_box(backup_failure(black_box(&root)));
        },
    );
    time(&row("migrations.backups_in", READ_BATCH), SAMPLES, || {
        let _ = black_box(prune(black_box(&backups), black_box(&newest)));
    });
}

/// One 2.4.4 event body. Input: its cursor. Output: the JSON body.
fn event_body(cursor: u64) -> String {
    serde_json::to_string(&Event {
        cursor: Cursor::new(cursor),
        request_id: RequestId::new(REQUEST).expect("request"),
        client_id: ClientId::new(CLIENT).expect("client"),
    })
    .expect("event")
}

/// Opens the store 2.4.4 kept the watch's events in, at the revision the 2.5 store reaches:
/// WAL, `state` and `events` as the engine makes them with [`EVENTS_KEPT`] events, and an
/// empty settings publication. Input: the folder. Output: the connection.
fn store(folder: &Path) -> Connection {
    let db = Connection::open(folder.join("engine.db")).expect("store");
    db.pragma_update(None, "journal_mode", "WAL").expect("wal");
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
         CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);
         CREATE TABLE settings_publication (singleton INTEGER PRIMARY KEY CHECK(singleton=1), body BLOB NOT NULL);",
    )
    .expect("schema");
    db.execute("INSERT INTO state VALUES (1, ?1)", [LOGGED as i64])
        .expect("state");
    for cursor in LOGGED - EVENTS_KEPT + 1..=LOGGED {
        db.execute(
            "INSERT INTO events VALUES (?1, ?2)",
            rusqlite::params![cursor as i64, event_body(cursor)],
        )
        .expect("event");
    }
    db
}

/// Times one call per sample in a transaction rolled back after it, so every sample starts
/// from the same store: the begin and the rollback run outside the timed span. Inputs: the
/// row (batch 1), the connection and the call. Output: none; prints the PERF line.
fn time_tx(row: &Row, db: &mut Connection, mut call: impl FnMut(&Transaction<'_>)) {
    sampled(row, SAMPLES, || {
        let tx = db.transaction().expect("tx");
        let started = Instant::now();
        call(&tx);
        let spent = nanos(started);
        tx.rollback().expect("rollback");
        spent
    });
}

/// Times the 2.4.4 code that did the job of each store call: the catch-up events read, the
/// event write with its revision and prune, and the WAL checkpoint after an owner delete,
/// which commits one small write first outside the timed span. Prints one PERF line per
/// call.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn storage_store_calls() {
    let temp = tempfile::tempdir().expect("temp");
    let mut db = store(temp.path());
    let config = resolve_config_bytes("", "").expect("config");
    assert_eq!(config.settings.events_retained as u64, EVENTS_KEPT);
    let request = RequestId::new(REQUEST).expect("request");
    let client = ClientId::new(CLIENT).expect("client");
    let now = LOGGED;
    {
        let tx = db.transaction().expect("tx");
        match events(&tx, now - CATCH_UP, now).expect("events") {
            Outcome::Events { events } => assert_eq!(events.len() as u64, CATCH_UP),
            _ => panic!("events"),
        }
        persist_event_ids(&tx, &config, &request, &client, now + 1).expect("persist");
        tx.rollback().expect("rollback");
    }
    {
        let tx = db.transaction().expect("tx");
        time(&row("events.logged", READ_BATCH), SAMPLES, || {
            let _ = black_box(events(black_box(&tx), now - CATCH_UP, now));
        });
        tx.rollback().expect("rollback");
    }
    time_tx(&row("events.persist", WRITE_BATCH), &mut db, |tx| {
        persist_event_ids(tx, &config, &request, &client, now + 1).expect("persist");
    });
    sampled(
        &row("state_log.replay.checkpoint", WRITE_BATCH),
        SAMPLES,
        || {
            db.execute(WAL_WRITE, []).expect("wal write");
            let started = Instant::now();
            db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .expect("checkpoint");
            nanos(started)
        },
    );
}

/// A step that changes nothing, so the upgrade rows time the upgrade itself. Input: the
/// transaction. Output: Ok.
fn no_change(_: &Transaction<'_>) -> Result<(), EngineError> {
    Ok(())
}

/// Steps 2 to [`NEWEST`], each changing nothing. Output: the steps.
fn steps() -> Vec<Step> {
    (2..=NEWEST).map(|to| Step { to, run: no_change }).collect()
}

/// An engine root in a canonical private temp folder holding the sized engine.db at a
/// version. Input: the version. Output: the folder guard, the root and the database path.
fn sized(at: i64) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::Builder::new()
        .tempdir_in(std::fs::canonicalize("/tmp").expect("tmp"))
        .expect("temp");
    let root = temp.path().join("engine");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .expect("root");
    let path = root.join("engine.db");
    let db = Connection::open(&path).expect("db");
    db.execute_batch(FIXTURE_SQL).expect("fixture");
    db.pragma_update(None, "user_version", at).expect("version");
    drop(db);
    (temp, root, path)
}

/// Removes every backup in a backups folder and keeps the folder, as an engine root holds it
/// between upgrades, outside the timed span. Input: the folder. Output: none.
fn clear_backups(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries {
        std::fs::remove_dir_all(entry.expect("entry").path()).expect("remove");
    }
}

/// Copies a folder tree, keeping each file's mode and making each folder 0700. Inputs: the
/// source and the target, which must not exist. Output: none; a failure panics.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(to)
        .expect("folder");
    for entry in std::fs::read_dir(from).expect("list") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy");
        }
    }
}

/// Puts an engine root back to a template's state outside the timed span: removes it and
/// copies the template over. Inputs: the template and the root. Output: none.
fn reset(template: &Path, root: &Path) {
    std::fs::remove_dir_all(root).expect("remove");
    copy_tree(template, root);
}

/// Times the 2.4.4 reading calls over one sized engine.db of 4,096 rows of 256 bytes, about
/// 1.1 MiB, with no settings sources: the upgrade check and an upgrade at the newest
/// version. Every fixture is built before the first timed call. Prints one PERF line per
/// call.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn storage_sized_control_calls() {
    let steps = steps();

    let (_backup_temp, _backup_root, backup_path) = sized(NEWEST);
    let (_upgrade_temp, _upgrade_root, upgrade_path) = sized(NEWEST);

    let read_only = Connection::open_with_flags(&backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("read only");
    check(&read_only, &steps).expect("check");
    time(&row("upgrade.check", READ_BATCH), SAMPLES, || {
        check(black_box(&read_only), black_box(&steps)).expect("check");
    });
    drop(read_only);

    let mut upgrade_db = Connection::open(&upgrade_path).expect("db");
    time(&row("upgrade.upgrade.newest", READ_BATCH), SAMPLES, || {
        upgrade(&mut upgrade_db, &upgrade_path, None, &steps).expect("newest");
    });
    let found: i64 = upgrade_db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(found, NEWEST);
}

/// Times the 2.4.4 flushing calls over one sized engine.db of 4,096 rows of 256 bytes, about
/// 1.1 MiB, with no settings sources, in a process of their own: backup, an upgrade by one
/// step, and 2.4.4's online-backup `restore` standing in for `restore_pinned` and
/// `put_back`. Rows that change the root reset it from a template before each call outside
/// the span. Prints one PERF line per call.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn storage_sized_flush_calls() {
    let steps = steps();

    let (_backup_temp, backup_root, backup_path) = sized(NEWEST);
    let backup_db = Connection::open(&backup_path).expect("db");
    let rows: i64 = backup_db
        .query_row("SELECT COUNT(*) FROM fixture", [], |row| row.get(0))
        .expect("rows");
    assert_eq!(rows, FIXTURE_ROWS);
    backup(&backup_db, &backup_path, None, NEWEST, NEWEST + 1).expect("backup");
    sampled(&row("migrations.backup", 1), HEAVY_SAMPLES, || {
        clear_backups(&backup_root.join("backups"));
        let started = Instant::now();
        black_box(backup(&backup_db, &backup_path, None, NEWEST, NEWEST + 1).expect("backup"));
        nanos(started)
    });
    drop(backup_db);

    let (_upgrade_temp, upgrade_root, upgrade_path) = sized(NEWEST);
    let mut upgrade_db = Connection::open(&upgrade_path).expect("db");
    sampled(&row("upgrade.upgrade.one_step", 1), HEAVY_SAMPLES, || {
        upgrade_db
            .pragma_update(None, "user_version", NEWEST - 1)
            .expect("version");
        clear_backups(&upgrade_root.join("backups"));
        let started = Instant::now();
        upgrade(&mut upgrade_db, &upgrade_path, None, &steps).expect("one step");
        nanos(started)
    });
    let found: i64 = upgrade_db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(found, NEWEST);
    drop(upgrade_db);

    let (_restore_temp, template, template_path) = sized(PINNED_FROM);
    let template_db = Connection::open(&template_path).expect("db");
    let pinned = backup(&template_db, &template_path, None, PINNED_FROM, NEWEST).expect("backup");
    let pinned_schema = schema(&template_db).expect("schema");
    template_db
        .pragma_update(None, "user_version", NEWEST)
        .expect("version");
    drop(template_db);
    let root = template.with_file_name("sample");
    copy_tree(&template, &root);
    let path = root.join("engine.db");
    let source = root.join("backups").join(pinned.file_name().expect("name"));
    for name in ["restore.restore_pinned", "restore.recovery.put_back"] {
        sampled(&row(name, 1), HEAVY_SAMPLES, || {
            reset(&template, &root);
            let started = Instant::now();
            let mut db = Connection::open(&path).expect("db");
            restore(&mut db, &source, PINNED_FROM, &pinned_schema).expect("restore");
            drop(db);
            nanos(started)
        });
    }
    let restored = Connection::open(&path).expect("db");
    let found: i64 = restored
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(found, PINNED_FROM);
}

/// The statements the diag row's held connections ran while counted, through the trace.
static DIAG_TRACED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Counts one traced statement and prints its text on one line. Input: the trace event.
/// Output: none.
fn diag_traced(event: rusqlite::trace::TraceEvent<'_>) {
    if let rusqlite::trace::TraceEvent::Stmt(_, sql) = event {
        DIAG_TRACED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        println!("DIAG-TRACE {}", sql.split_whitespace().collect::<Vec<_>>().join(" "));
    }
}

/// A diag setting from the environment. Inputs: its name and the value when unset. Output:
/// the value.
fn diag_env(name: &str, unset: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| unset.to_owned())
}

/// Prints the journal mode, synchronous level and fullfsync flag a connection runs with.
/// Inputs: the row name and the connection. Output: none.
fn diag_pragmas(name: &str, db: &Connection) {
    let journal: String = db
        .query_row("PRAGMA journal_mode", [], |found| found.get(0))
        .expect("journal mode");
    let synchronous: i64 = db
        .query_row("PRAGMA synchronous", [], |found| found.get(0))
        .expect("synchronous");
    let fullfsync: i64 = db
        .query_row("PRAGMA fullfsync", [], |found| found.get(0))
        .expect("fullfsync");
    println!(
        "DIAG-PRAGMA {name} journal_mode={journal} synchronous={synchronous} fullfsync={fullfsync}"
    );
}

/// Turns the trace on for a held connection when the run counts. Inputs: the connection
/// and whether it counts. Output: none.
fn diag_trace(db: &Connection, counting: bool) {
    if counting {
        db.trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(diag_traced),
        );
    }
}

/// The control call: one written file synced, then one insert committed on a held
/// connection, so the counts show one Rust sync and SQLite's commit syncs. Inputs: the temp
/// folder and whether the run counts. Output: the call.
fn diag_control(temp: &Path, counting: bool) -> Box<dyn FnMut()> {
    let path = temp.join("control.db");
    let db = Connection::open(&path).expect("db");
    db.execute_batch("CREATE TABLE control (x INTEGER)")
        .expect("table");
    diag_pragmas("control", &db);
    diag_trace(&db, counting);
    let file = temp.join("control.bin");
    Box::new(move || {
        std::fs::write(&file, b"x").expect("write");
        std::fs::File::open(&file)
            .and_then(|opened| opened.sync_all())
            .expect("sync");
        db.execute_batch("INSERT INTO control VALUES (1)")
            .expect("insert");
    })
}

/// Runs a diag call: `count` runs DIAG_CALLS calls between two marker lines with the trace
/// count, `loop` prints its pid and calls until DIAG_SECS pass, so a sampler can attach.
/// Both end by themselves. Inputs: the row name, the mode, the call and the limits.
/// Output: none.
fn diag_run(name: &str, mode: &str, call: &mut dyn FnMut(), calls: usize, secs: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    match mode {
        "count" => {
            DIAG_TRACED.store(0, Relaxed);
            println!("DIAG-CALLS-START {name} calls={calls}");
            for _ in 0..calls {
                call();
            }
            println!(
                "DIAG-CALLS-END {name} calls={calls} traced={}",
                DIAG_TRACED.load(Relaxed)
            );
        }
        "loop" => {
            println!("DIAG-READY {name} pid={}", std::process::id());
            std::io::Write::flush(&mut std::io::stdout()).expect("flush");
            let started = Instant::now();
            let mut made = 0_u64;
            while started.elapsed().as_secs() < secs {
                call();
                made += 1;
            }
            println!("DIAG-LOOP {name} calls={made} secs={secs}");
        }
        other => panic!("no diag mode {other}"),
    }
}

/// Checks an engine.db as the product leaves it after its last close on WAL and prints
/// `DIAG-SIDE` with its `-wal` and `-shm` sizes, or `absent`, and PERSIST_WAL as `not read`,
/// since no safe call reads it. Asserts the header says WAL and any kept `-wal` holds 0
/// bytes. Input: the engine.db path. Output: none; panics on a mismatch.
fn assert_wal_closed(path: &Path) {
    let header = std::fs::read(path).expect("read");
    assert_eq!((header[18], header[19]), (2, 2));
    let side = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        std::fs::metadata(name).ok().map(|found| found.len())
    };
    let shown = |size: Option<u64>| size.map_or("absent".to_owned(), |bytes| bytes.to_string());
    let (wal, shm) = (side("-wal"), side("-shm"));
    println!(
        "DIAG-SIDE journal=wal wal={} shm={} persist_wal=not read",
        shown(wal),
        shown(shm)
    );
    assert!(wal.is_none_or(|bytes| bytes == 0));
}

/// Builds the restore stand-in diag fixture as the timed row does: a sized engine.db at the
/// pinned version, put in WAL first when asked, its backup and schema, then the version raised
/// to the newest. Input: whether WAL. Output: the temp guard, the template, the root, its
/// engine.db, the copy and schema.
fn diag_restore(
    wal: bool,
) -> (
    tempfile::TempDir,
    PathBuf,
    PathBuf,
    PathBuf,
    PathBuf,
    Vec<String>,
) {
    let (guard, template, template_path) = sized(PINNED_FROM);
    let template_db = Connection::open(&template_path).expect("db");
    if wal {
        let mode: String = template_db
            .query_row("PRAGMA journal_mode=WAL", [], |found| found.get(0))
            .expect("wal");
        assert_eq!(mode, "wal");
    }
    let pinned = backup(&template_db, &template_path, None, PINNED_FROM, NEWEST).expect("backup");
    let pinned_schema = schema(&template_db).expect("schema");
    template_db
        .pragma_update(None, "user_version", NEWEST)
        .expect("version");
    drop(template_db);
    if wal {
        assert_wal_closed(&template_path);
    }
    let root = template.with_file_name("sample");
    copy_tree(&template, &root);
    let path = root.join("engine.db");
    let source = root.join("backups").join(pinned.file_name().expect("name"));
    (guard, template, root, path, source, pinned_schema)
}

/// Runs one diag row for the farm flame and count job, never a timing: DIAG_ROW is
/// backups_in (the prune stand-in), backup, restore (the restore stand-in), its reset-only
/// row, both on a WAL engine.db (`_wal`), pragmas_wal or control, DIAG_MODE is count or loop,
/// DIAG_CALLS and DIAG_SECS bound the calls and the loop. The fixtures and calls are the
/// bench rows' own. Prints DIAG lines and ends by itself.
#[test]
#[ignore = "diag row: run through the farm flame job"]
fn storage_diag_calls() {
    let name = diag_env("DIAG_ROW", "control");
    let mode = diag_env("DIAG_MODE", "count");
    let calls: usize = diag_env("DIAG_CALLS", "10").parse().expect("calls");
    let secs: u64 = diag_env("DIAG_SECS", "40").parse().expect("secs");
    assert!(calls <= 1000);
    assert!(secs <= 300);
    let counting = mode == "count";
    let temp = tempfile::Builder::new()
        .tempdir_in(std::fs::canonicalize("/tmp").expect("tmp"))
        .expect("temp");
    let mut call: Box<dyn FnMut()> = match name.as_str() {
        "backups_in" => {
            let (root, newest) = engine_root(temp.path());
            let backups = root.join("backups");
            println!("DIAG-PRAGMA backups_in no-connection");
            Box::new(move || {
                prune(black_box(&backups), black_box(&newest)).expect("prune");
            })
        }
        "backup" => {
            let (guard, root, path) = sized(NEWEST);
            let db = Connection::open(&path).expect("db");
            diag_pragmas("backup", &db);
            diag_trace(&db, counting);
            Box::new(move || {
                let _ = &guard;
                clear_backups(&root.join("backups"));
                black_box(backup(&db, &path, None, NEWEST, NEWEST + 1).expect("backup"));
            })
        }
        "restore" | "restore_reset" | "restore_wal" | "restore_wal_reset" => {
            let (guard, template, root, path, source, pinned_schema) =
                diag_restore(name.contains("_wal"));
            let only_reset = name.ends_with("_reset");
            println!("DIAG-PRAGMA {name} own-connections");
            Box::new(move || {
                let _ = &guard;
                reset(&template, &root);
                if !only_reset {
                    let mut db = Connection::open(&path).expect("db");
                    restore(&mut db, &source, PINNED_FROM, &pinned_schema).expect("restore");
                    drop(db);
                }
            })
        }
        "pragmas_wal" => {
            let (guard, _template, _root, path, source, _pinned_schema) = diag_restore(true);
            for (label, file) in [("L", path), ("P", source.join("engine.db"))] {
                let read = Connection::open(&file).and_then(|db| {
                    let journal: String =
                        db.query_row("PRAGMA journal_mode", [], |found| found.get(0))?;
                    let synchronous: i64 =
                        db.query_row("PRAGMA synchronous", [], |found| found.get(0))?;
                    let fullfsync: i64 =
                        db.query_row("PRAGMA fullfsync", [], |found| found.get(0))?;
                    Ok(format!(
                        "journal_mode={journal} synchronous={synchronous} fullfsync={fullfsync}"
                    ))
                });
                match read {
                    Ok(line) => println!("DIAG-PRAGMA pragmas_wal {label} {line}"),
                    Err(cause) => println!("DIAG-PRAGMA pragmas_wal {label} error={cause}"),
                }
            }
            Box::new(move || {
                let _ = &guard;
            })
        }
        "control" => diag_control(temp.path(), counting),
        other => panic!("no diag row {other}"),
    };
    diag_run(&name, &mode, &mut *call, calls, secs);
}
