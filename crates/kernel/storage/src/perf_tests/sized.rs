use std::hint::black_box;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use super::{nanos, sampled};

use rusqlite::{Connection, OpenFlags, Transaction};

use super::row;
use crate::StorageError;
use crate::migrations::{BACKUPS, DATABASE, backup, check_copy};
use crate::perf_kit::{SAMPLES, time};
use crate::restore::recovery::{Recovery, continue_2_5, finish, put_back, recovery};
use crate::restore::{
    Hooks, RECORD_FAILED, RECORD_RESTORING, RESTORE_RECORD_FILE, RESTORE_ROLLBACK_FAILED,
    read_restore_record, restore_pinned, write_restore_record,
};
use crate::upgrade::{Step, check, upgrade};

/// The sized engine.db both builds time: 4,096 rows of 256 bytes, about 1.1 MiB. The same
/// bytes are in the 2.4.4 twin file.
const FIXTURE_SQL: &str = "CREATE TABLE fixture (id INTEGER PRIMARY KEY, body TEXT NOT NULL);
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 4096)
INSERT INTO fixture SELECT i, printf('%0256d', i) FROM n;";
const FIXTURE_ROWS: i64 = 4096;
const NEWEST: i64 = 12;
const PINNED_FROM: i64 = 11;
const HEAVY_SAMPLES: usize = 40;
const READ_BATCH: usize = 10;

/// No settings texts: the 2.4.4 twin passes no settings sources either. Output: an empty list.
fn no_texts() -> Result<Vec<(&'static str, String)>, StorageError> {
    Ok(Vec::new())
}

/// No agent runs. Input: the connection. Output: false.
fn idle(_: &Connection) -> Result<bool, StorageError> {
    Ok(false)
}

/// A step that changes nothing, so the upgrade rows time the upgrade itself. Input: the
/// transaction. Output: Ok.
fn no_change(_: &Transaction<'_>) -> Result<(), StorageError> {
    Ok(())
}

/// Steps 2 to [`NEWEST`], each changing nothing. Output: the steps.
fn steps() -> Vec<Step> {
    (2..=NEWEST).map(|to| Step { to, run: no_change }).collect()
}

/// Hooks that never refuse and never sweep. Output: the hooks.
fn quiet_hooks() -> Hooks<'static> {
    Hooks {
        texts: &no_texts,
        busy: &idle,
        after_restore: &|_, _, _| {},
    }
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
    let path = root.join(DATABASE);
    let db = Connection::open(&path).expect("db");
    db.execute_batch(FIXTURE_SQL).expect("fixture");
    db.pragma_update(None, "user_version", at).expect("version");
    drop(db);
    (temp, root, path)
}

/// The sized engine.db upgraded from 2.4: a checked `11-to-12` backup holds it at version
/// 11, and engine.db is at version 12. Output: the folder guard, the root and the path.
fn upgraded() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let (temp, root, path) = sized(PINNED_FROM);
    let db = Connection::open(&path).expect("db");
    backup(
        &db,
        &path,
        &no_texts,
        (PINNED_FROM, NEWEST),
        SystemTime::now(),
    )
    .expect("backup");
    db.pragma_update(None, "user_version", NEWEST)
        .expect("version");
    drop(db);
    (temp, root, path)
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

/// Puts an engine root back to a template's state outside the timed span: removes it and
/// copies the template over. Inputs: the template and the root. Output: none.
fn reset(template: &Path, root: &Path) {
    std::fs::remove_dir_all(root).expect("remove");
    copy_tree(template, root);
}

/// The kept copy a restore names in its record. Input: the root. Output: its name.
fn named_copy(root: &Path) -> String {
    let line = read_restore_record(root).expect("record");
    line.split(' ').nth(1).expect("copy").to_owned()
}

/// Times the reading calls over one sized engine.db of 4,096 rows of 256 bytes, about
/// 1.1 MiB: the copy check, the upgrade check, an upgrade at the newest version and the
/// recovery read. Every fixture is built before the first timed call, so no flushing call
/// runs between the timed rows. Prints one PERF line per call.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn storage_sized_control_calls() {
    let steps = steps();

    let (_backup_temp, _backup_root, backup_path) = sized(NEWEST);
    let backup_db = Connection::open(&backup_path).expect("db");
    let copy = backup(
        &backup_db,
        &backup_path,
        &no_texts,
        (NEWEST, NEWEST + 1),
        SystemTime::now(),
    )
    .expect("backup");
    check_copy(&backup_db, &copy.join(DATABASE)).expect("copy check");
    let rows: i64 = backup_db
        .query_row("SELECT COUNT(*) FROM fixture", [], |row| row.get(0))
        .expect("rows");
    assert_eq!(rows, FIXTURE_ROWS);
    let (_upgrade_temp, _upgrade_root, upgrade_path) = sized(NEWEST);
    let (_restore_temp, template, template_path) = upgraded();
    let root = template.with_file_name("sample");
    copy_tree(&template, &root);
    let path = root.join(DATABASE);
    restore_pinned(&path, &quiet_hooks()).expect("restore");
    let kept = named_copy(&root);
    assert_eq!(
        recovery(&path).expect("recovery"),
        Some(Recovery::Finished { copy: kept })
    );

    time(&row("migrations.check_copy", 1), HEAVY_SAMPLES, || {
        check_copy(black_box(&backup_db), black_box(&copy.join(DATABASE))).expect("copy check");
    });
    drop(backup_db);

    let read_only = Connection::open_with_flags(&backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("read only");
    check(&read_only, &steps).expect("check");
    time(&row("upgrade.check", READ_BATCH), SAMPLES, || {
        check(black_box(&read_only), black_box(&steps)).expect("check");
    });
    drop(read_only);

    let mut upgrade_db = Connection::open(&upgrade_path).expect("db");
    time(&row("upgrade.upgrade.newest", READ_BATCH), SAMPLES, || {
        upgrade(&mut upgrade_db, &upgrade_path, &no_texts, &steps).expect("newest");
    });
    let found: i64 = upgrade_db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(found, NEWEST);
    drop(upgrade_db);

    time(&row("restore.recovery.recovery", 1), HEAVY_SAMPLES, || {
        black_box(recovery(black_box(&path)).expect("recovery"));
    });
    assert!(template_path.is_file());
}

/// Times the flushing calls over one sized engine.db of 4,096 rows of 256 bytes, about
/// 1.1 MiB: backup, an upgrade by one step, the pinned restore, finish, put back and
/// continue, in a process of their own so their flushes never run beside the reading rows.
/// Rows that change the root reset it from a template before each call outside the timed
/// span. No settings texts are kept on either build. Prints one PERF line per call.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn storage_sized_flush_calls() {
    let steps = steps();

    let (_backup_temp, backup_root, backup_path) = sized(NEWEST);
    let backup_db = Connection::open(&backup_path).expect("db");
    let copy = backup(
        &backup_db,
        &backup_path,
        &no_texts,
        (NEWEST, NEWEST + 1),
        SystemTime::now(),
    )
    .expect("backup");
    check_copy(&backup_db, &copy.join(DATABASE)).expect("copy check");
    let rows: i64 = backup_db
        .query_row("SELECT COUNT(*) FROM fixture", [], |row| row.get(0))
        .expect("rows");
    assert_eq!(rows, FIXTURE_ROWS);
    sampled(&row("migrations.backup", 1), HEAVY_SAMPLES, || {
        clear_backups(&backup_root.join(BACKUPS));
        let started = Instant::now();
        black_box(
            backup(
                &backup_db,
                &backup_path,
                &no_texts,
                (NEWEST, NEWEST + 1),
                SystemTime::now(),
            )
            .expect("backup"),
        );
        nanos(started)
    });
    drop(backup_db);

    let (_upgrade_temp, upgrade_root, upgrade_path) = sized(NEWEST);
    let mut upgrade_db = Connection::open(&upgrade_path).expect("db");
    sampled(&row("upgrade.upgrade.one_step", 1), HEAVY_SAMPLES, || {
        upgrade_db
            .pragma_update(None, "user_version", NEWEST - 1)
            .expect("version");
        clear_backups(&upgrade_root.join(BACKUPS));
        let started = Instant::now();
        upgrade(&mut upgrade_db, &upgrade_path, &no_texts, &steps).expect("one step");
        nanos(started)
    });
    let found: i64 = upgrade_db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(found, NEWEST);
    drop(upgrade_db);

    let (_restore_temp, template, template_path) = upgraded();
    let root = template.with_file_name("sample");
    copy_tree(&template, &root);
    let path = root.join(DATABASE);
    let hooks = quiet_hooks();
    restore_pinned(&path, &hooks).expect("restore");
    let kept = named_copy(&root);
    assert_eq!(
        recovery(&path).expect("recovery"),
        Some(Recovery::Finished { copy: kept.clone() })
    );
    sampled(&row("restore.restore_pinned", 1), HEAVY_SAMPLES, || {
        reset(&template, &root);
        let started = Instant::now();
        black_box(restore_pinned(&path, &hooks).expect("restore"));
        nanos(started)
    });

    reset(&template, &root);
    restore_pinned(&path, &hooks).expect("restore");
    let finished = template.with_file_name("finished");
    let _ = std::fs::remove_dir_all(&finished);
    copy_tree(&root, &finished);
    let kept = named_copy(&finished);
    let restoring = format!("{RECORD_RESTORING} {kept}");
    sampled(&row("restore.recovery.finish", 1), HEAVY_SAMPLES, || {
        write_restore_record(&root, &restoring).expect("record");
        let started = Instant::now();
        black_box(finish(&path, &|_, _, _| {}).expect("finish"));
        nanos(started)
    });

    let failed = format!("{RECORD_FAILED} {RESTORE_ROLLBACK_FAILED} {kept}");
    reset(&finished, &root);
    write_restore_record(&root, &failed).expect("record");
    let broken = template.with_file_name("broken");
    copy_tree(&root, &broken);
    assert_eq!(
        recovery(&path).expect("recovery"),
        Some(Recovery::PutBack { copy: kept.clone() })
    );
    sampled(&row("restore.recovery.put_back", 1), HEAVY_SAMPLES, || {
        reset(&broken, &root);
        let started = Instant::now();
        black_box(put_back(&path).expect("put back"));
        nanos(started)
    });

    reset(&template, &root);
    write_restore_record(&root, &restoring).expect("record");
    assert_eq!(recovery(&path).expect("recovery"), Some(Recovery::Continue));
    sampled(
        &row("restore.recovery.continue_2_5", 1),
        HEAVY_SAMPLES,
        || {
            write_restore_record(&root, &restoring).expect("record");
            let started = Instant::now();
            continue_2_5(&path).expect("continue");
            nanos(started)
        },
    );
    assert!(!root.join(RESTORE_RECORD_FILE).exists());
    assert!(template_path.is_file());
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

/// The sized engine.db upgraded from 2.4 as [`upgraded`] makes it, with engine.db put in WAL
/// first as the engine keeps it, so the backup, the template and every copy start from a
/// WAL file with the `-wal` and `-shm` its last close leaves. Output: as [`upgraded`].
fn upgraded_wal() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let (temp, root, path) = sized(PINNED_FROM);
    let db = Connection::open(&path).expect("db");
    let mode: String = db
        .query_row("PRAGMA journal_mode=WAL", [], |found| found.get(0))
        .expect("wal");
    assert_eq!(mode, "wal");
    backup(
        &db,
        &path,
        &no_texts,
        (PINNED_FROM, NEWEST),
        SystemTime::now(),
    )
    .expect("backup");
    db.pragma_update(None, "user_version", NEWEST)
        .expect("version");
    drop(db);
    assert_wal_closed(&path);
    (temp, root, path)
}

/// Prints the journal mode, synchronous level and fullfsync flag of a fresh connection to
/// one file of the WAL fixture, opened with the flags its connection in the call uses, or
/// the error when it cannot open or read. Inputs: the label, the path and the flags.
/// Output: none.
fn diag_file_pragmas(label: &str, path: &Path, flags: OpenFlags) {
    let read = Connection::open_with_flags(path, flags).and_then(|db| {
        let journal: String = db.query_row("PRAGMA journal_mode", [], |found| found.get(0))?;
        let synchronous: i64 = db.query_row("PRAGMA synchronous", [], |found| found.get(0))?;
        let fullfsync: i64 = db.query_row("PRAGMA fullfsync", [], |found| found.get(0))?;
        Ok(format!(
            "journal_mode={journal} synchronous={synchronous} fullfsync={fullfsync}"
        ))
    });
    match read {
        Ok(line) => println!("DIAG-PRAGMA pragmas_wal {label} {line}"),
        Err(cause) => println!("DIAG-PRAGMA pragmas_wal {label} error={cause}"),
    }
}

/// Builds the restore_pinned diag fixture as the timed row does: an upgraded root copied
/// from its template, restored once and checked to be finished, with engine.db in WAL
/// when asked. Input: whether WAL. Output: the temp guard, the template, the root and its
/// engine.db path.
fn diag_pinned(wal: bool) -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let (guard, template, _template_path) = match wal {
        true => upgraded_wal(),
        false => upgraded(),
    };
    let root = template.with_file_name("sample");
    copy_tree(&template, &root);
    let path = root.join(DATABASE);
    restore_pinned(&path, &quiet_hooks()).expect("restore");
    let kept = named_copy(&root);
    assert_eq!(
        recovery(&path).expect("recovery"),
        Some(Recovery::Finished { copy: kept })
    );
    (guard, template, root, path)
}

/// Builds the put_back diag fixture as the timed row does: a restored root whose record
/// says the rollback failed, kept as a broken template, checked to offer a put-back. Input:
/// whether WAL. Output: the temp guard, the broken template, the root and its engine.db path.
fn diag_broken(wal: bool) -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let (guard, template, root, path) = diag_pinned(wal);
    reset(&template, &root);
    restore_pinned(&path, &quiet_hooks()).expect("restore");
    let kept = named_copy(&root);
    let failed = format!("{RECORD_FAILED} {RESTORE_ROLLBACK_FAILED} {kept}");
    write_restore_record(&root, &failed).expect("record");
    let broken = template.with_file_name("broken");
    copy_tree(&root, &broken);
    assert_eq!(
        recovery(&path).expect("recovery"),
        Some(Recovery::PutBack { copy: kept })
    );
    (guard, broken, root, path)
}

/// Runs one diag row for the farm flame and count job, never a timing: DIAG_ROW is
/// backups_in, backup, restore_pinned, put_back, their reset-only rows, each also on a WAL
/// engine.db (`_wal`), pragmas_wal or control; DIAG_MODE is count or loop, DIAG_CALLS and
/// DIAG_SECS bound the calls and the loop. Prints DIAG lines and ends by itself.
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
            let root = super::root_files::engine_root(temp.path());
            let backups = root.join(BACKUPS);
            let found = crate::migrations::backups_in(&backups).expect("backups");
            assert_eq!(found.len(), 5);
            let made = backups.join(&found[found.len() - 1].1);
            println!("DIAG-PRAGMA backups_in no-connection");
            Box::new(move || {
                crate::migrations::prune(black_box(&backups), black_box(&made), super::at())
                    .expect("prune");
            })
        }
        "backup" => {
            let (guard, root, path) = sized(NEWEST);
            let db = Connection::open(&path).expect("db");
            diag_pragmas("backup", &db);
            diag_trace(&db, counting);
            Box::new(move || {
                let _ = &guard;
                clear_backups(&root.join(BACKUPS));
                black_box(
                    backup(
                        &db,
                        &path,
                        &no_texts,
                        (NEWEST, NEWEST + 1),
                        SystemTime::now(),
                    )
                    .expect("backup"),
                );
            })
        }
        "restore_pinned"
        | "restore_pinned_reset"
        | "restore_pinned_wal"
        | "restore_pinned_wal_reset" => {
            let (guard, template, root, path) = diag_pinned(name.contains("_wal"));
            let only_reset = name.ends_with("_reset");
            println!("DIAG-PRAGMA {name} own-connections");
            Box::new(move || {
                let _ = &guard;
                reset(&template, &root);
                if !only_reset {
                    black_box(restore_pinned(&path, &quiet_hooks()).expect("restore"));
                }
            })
        }
        "put_back" | "put_back_reset" | "put_back_wal" | "put_back_wal_reset" => {
            let (guard, broken, root, path) = diag_broken(name.contains("_wal"));
            let only_reset = name.ends_with("_reset");
            println!("DIAG-PRAGMA {name} own-connections");
            Box::new(move || {
                let _ = &guard;
                reset(&broken, &root);
                if !only_reset {
                    black_box(put_back(&path).expect("put back"));
                }
            })
        }
        "pragmas_wal" => {
            let (guard, _template, root, path) = diag_pinned(true);
            let writable = OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW;
            let only_read = OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW;
            let kept = root.join(BACKUPS).join(named_copy(&root)).join(DATABASE);
            let pinned = std::fs::read_dir(root.join(BACKUPS))
                .expect("backups")
                .map(|entry| entry.expect("entry").path())
                .find(|folder| {
                    folder
                        .file_name()
                        .and_then(|found| found.to_str())
                        .is_some_and(|found| found.starts_with(&format!("{PINNED_FROM}-to-")))
                })
                .expect("pinned")
                .join(DATABASE);
            diag_file_pragmas("L", &path, writable);
            diag_file_pragmas("P", &pinned, writable);
            diag_file_pragmas("K", &kept, writable);
            diag_file_pragmas("U", &kept, only_read);
            let live = Connection::open_with_flags(&path, writable).expect("live");
            live.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")
                .expect("alone");
            let locking: String = live
                .query_row("PRAGMA locking_mode", [], |found| found.get(0))
                .expect("locking");
            println!("DIAG-PRAGMA pragmas_wal L locking_mode={locking}");
            drop(live);
            Box::new(move || {
                let _ = &guard;
            })
        }
        "control" => diag_control(temp.path(), counting),
        other => panic!("no diag row {other}"),
    };
    diag_run(&name, &mode, &mut *call, calls, secs);
}
