use super::super::{open, open_by, refused, steps, steps::Step};
#[cfg(unix)]
use super::old::keeps;
use super::old::{and_then, bytes, everything, made_by, number, old_store, store_of, today};
use rusqlite::{Connection, Transaction};
use std::fs;
use std::path::{Path, PathBuf};

fn folder(root: &Path) -> PathBuf {
    root.join("backups")
}

/// The names in the folder of the copies, sorted, none for a missing folder.
fn names(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(folder(root)) else {
        return Vec::new();
    };
    let mut names: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The one copy of a store that was at version 0.
#[track_caller]
fn only_copy(root: &Path) -> PathBuf {
    let names = names(root);
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(
        names[0].starts_with("engine-") && names[0].ends_with("-v0.db"),
        "{names:?}"
    );
    folder(root).join(&names[0])
}

#[test]
fn an_old_store_is_copied_whole_before_it_changes() {
    let root = old_store(&[steps::SHAPE_1]);
    let writer = Connection::open(store_of(root.path())).unwrap();
    writer
        .execute_batch("UPDATE state SET revision = 77")
        .unwrap();
    assert!(
        bytes(root.path())[1]
            .as_ref()
            .is_some_and(|log| !log.is_empty())
    );
    let held = everything(&writer);
    drop(open_by(root.path(), &and_then(forgets_accounts)).unwrap());
    let copy = only_copy(root.path());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&folder(root.path())), mode(&copy)), (0o700, 0o600));
    }
    let copy = Connection::open(copy).unwrap();
    assert_eq!(everything(&copy), held);
    assert_eq!(number(&copy), 0);
}

fn forgets_accounts(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM model_accounts", []).map(drop)
}

#[test]
fn a_new_store_and_an_up_to_date_one_are_not_copied() {
    let root = tempfile::tempdir().unwrap();
    drop(open(root.path()).unwrap());
    drop(open(root.path()).unwrap());
    assert!(!folder(root.path()).exists());
}

#[test]
fn a_failed_step_leaves_no_copy() {
    let root = old_store(&[steps::SHAPE_1]);
    let fails = and_then(|tx| tx.execute_batch("nonsense"));
    for _ in 0..3 {
        let refusal = open_by(root.path(), &fails).map(drop).unwrap_err();
        assert_eq!(refusal, refused("host_store_upgrade"));
        assert_eq!(names(root.path()), Vec::<String>::new());
    }
}

#[test]
fn the_three_newest_copies_stay_and_nothing_else_in_the_folder_goes() {
    let root = old_store(&[steps::SHAPE_1]);
    fs::create_dir(folder(root.path())).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(folder(root.path()), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let ahead = "engine-9000000000000-v0.db";
    for name in ["engine-0000000000001-v0.db", ahead, "engine-mine.db"] {
        fs::write(folder(root.path()).join(name), name).unwrap();
    }
    for revision in 0..3 {
        set_revision(root.path(), revision);
        drop(open(root.path()).unwrap());
        fs::remove_file(store_of(root.path())).unwrap();
        drop(made_by(root.path(), &[steps::SHAPE_1]));
    }
    assert_eq!(
        names(root.path()),
        [
            "engine-9000000000001-v0.db",
            "engine-9000000000002-v0.db",
            "engine-9000000000003-v0.db",
            "engine-mine.db",
        ],
        "a copy made now is never older than one that was there"
    );
}

fn set_revision(root: &Path, revision: i64) {
    let db = Connection::open(store_of(root)).unwrap();
    db.execute("UPDATE state SET revision = ?1", [revision])
        .unwrap();
}

/// A step after which the commit itself fails, as SQLite does when a commit hook says so.
fn cannot_commit(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM model_accounts", [])?;
    tx.commit_hook(Some(|| true))
}

/// Changes a store by steps whose commit fails and checks that the store is as it was.
#[track_caller]
fn fails_to_commit(root: &Path) {
    let db = Connection::open(store_of(root)).unwrap();
    let held = (number(&db), everything(&db));
    let steps = and_then(cannot_commit);
    let refusal = open_by(root, &steps).map(drop).unwrap_err();
    assert_eq!(refusal, refused("host_store_upgrade"));
    assert_eq!((number(&db), everything(&db)), held);
}

#[test]
fn a_commit_that_fails_again_and_again_leaves_the_store_as_it_was_and_one_copy() {
    let root = old_store(&[steps::SHAPE_1]);
    let held = everything(&Connection::open(store_of(root.path())).unwrap());
    for _ in 0..5 {
        fails_to_commit(root.path());
    }
    let copy = Connection::open(only_copy(root.path())).unwrap();
    assert_eq!(everything(&copy), held);
}

#[test]
fn the_copy_of_a_committed_change_outlives_any_number_of_failed_commits() {
    let root = old_store(&[steps::SHAPE_1]);
    drop(open(root.path()).unwrap());
    let committed = names(root.path());
    for _ in 0..5 {
        fails_to_commit(root.path());
    }
    let after = names(root.path());
    assert_eq!(after.len(), 2, "{after:?}");
    assert!(after.contains(&committed[0]), "{committed:?} in {after:?}");
}

#[test]
fn the_copy_of_the_older_version_outlives_failed_commits_of_a_store_that_differs() {
    let root = old_store(&[steps::SHAPE_1]);
    drop(open(root.path()).unwrap());
    let committed = names(root.path());
    for revision in 0..5 {
        set_revision(root.path(), revision);
        fails_to_commit(root.path());
    }
    let after = names(root.path());
    assert_eq!(after.len(), 3, "{after:?}");
    assert!(after.contains(&committed[0]), "{committed:?} in {after:?}");
}

#[test]
fn failed_changes_of_a_store_that_differs_each_time_keep_three_copies() {
    let root = old_store(&[steps::SHAPE_1]);
    for revision in 0..6 {
        set_revision(root.path(), revision);
        fails_to_commit(root.path());
    }
    let names = names(root.path());
    assert_eq!(names.len(), 3, "{names:?}");
    let newest = Connection::open(folder(root.path()).join(&names[2])).unwrap();
    let revision: i64 = newest
        .query_row("SELECT revision FROM state", [], |row| row.get(0))
        .unwrap();
    assert_eq!(revision, 5);
}

/// Opens an old store that must stay as it is for want of a copy. Input: the root.
#[cfg(unix)]
#[track_caller]
fn has_no_copy(root: &Path) {
    let before = bytes(root);
    let refusal = open(root).map(drop).unwrap_err();
    assert_eq!(refusal, refused("host_store_copy"));
    assert_eq!(bytes(root), before, "the store changed without a copy");
}

#[cfg(unix)]
#[test]
fn a_folder_that_takes_no_copy_leaves_the_store_as_it_was() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = old_store(&[steps::SHAPE_1]);
    let folder = folder(root.path());
    fs::create_dir(&folder).unwrap();
    let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o500);
    has_no_copy(root.path());
    allow(0o755);
    has_no_copy(root.path());
    allow(0o700);
    drop(open(root.path()).unwrap());
    only_copy(root.path());
}

#[cfg(unix)]
#[test]
fn a_link_in_place_of_the_copies_or_a_copy_is_never_written_through() {
    use std::os::unix::fs::symlink;
    let elsewhere = tempfile::tempdir().unwrap();
    let root = old_store(&[steps::SHAPE_1]);
    symlink(elsewhere.path(), folder(root.path())).unwrap();
    has_no_copy(root.path());
    assert_eq!(fs::read_dir(elsewhere.path()).unwrap().count(), 0);

    fs::remove_file(folder(root.path())).unwrap();
    crate::layout::private_dirs()
        .create(folder(root.path()))
        .unwrap();
    let other = elsewhere.path().join("other");
    fs::write(&other, "someone's").unwrap();
    symlink(&other, folder(root.path()).join("unfinished.db")).unwrap();
    drop(open(root.path()).unwrap());
    assert_eq!(fs::read(&other).unwrap(), b"someone's");
    only_copy(root.path());
}

#[test]
fn an_old_store_with_a_damaged_page_is_refused_and_left_as_it_is() {
    use std::io::{Seek as _, SeekFrom, Write as _};
    let root = old_store(&[steps::SHAPE_1]);
    let path = store_of(root.path());
    let page: u32 = {
        let db = Connection::open(&path).unwrap();
        let sql = "SELECT rootpage FROM sqlite_schema WHERE name = 'model_accounts'";
        db.query_row(sql, [], |row| row.get(0)).unwrap()
    };
    let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.seek(SeekFrom::Start(u64::from(page - 1) * 4096))
        .unwrap();
    file.write_all(&[0xff; 4096]).unwrap();
    drop(file);
    let before = bytes(root.path());
    let refusal = open(root.path()).map(drop).unwrap_err();
    assert_eq!(refusal, refused("host_store_damaged"));
    assert_eq!(bytes(root.path()), before);
    assert_eq!(names(root.path()), Vec::<String>::new());
}

/// The state root a second process of this binary opens, and how far it goes.
const ROOT_ENV: &str = "CRAZYAGENT_STORE_ROOT";
const STOP_ENV: &str = "CRAZYAGENT_STORE_STOP";

/// Says that this process is where it is to be killed, and stays there.
fn stops_here() -> ! {
    println!("stopped here");
    loop {
        std::thread::park();
    }
}

/// Says that this process is where it stops, and stays there until it is told to go on.
fn waits_here() {
    println!("stopped here");
    std::io::stdin().read_line(&mut String::new()).unwrap();
}

/// The second process of the rows below: it changes an old store as [`open`] does, and stops
/// where it is told. It does nothing when no row started it.
#[test]
fn a_second_process_that_changes_a_store() {
    let Some(root) = std::env::var_os(ROOT_ENV) else {
        return;
    };
    let stop = std::env::var(STOP_ENV).unwrap();
    if stop == "holding" {
        let db = Connection::open(store_of(Path::new(&root))).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        stops_here();
    }
    let steps = match stop.as_str() {
        "nowhere" => steps::STEPS.to_vec(),
        "after" => {
            let _open = open(Path::new(&root)).unwrap();
            stops_here();
        }
        "named" => vec![Step {
            to: 1,
            run: |tx| {
                (steps::STEPS[0].run)(tx)?;
                tx.commit_hook(Some(|| stops_here()))
            },
        }],
        "named, then on" => vec![Step {
            to: 1,
            run: |tx| {
                (steps::STEPS[0].run)(tx)?;
                tx.commit_hook(Some(|| {
                    waits_here();
                    false
                }))
            },
        }],
        "before" => vec![Step {
            to: 1,
            run: |_| stops_here(),
        }],
        _ => and_then(|tx| {
            tx.execute_batch(
                "PRAGMA cache_size = 1; DELETE FROM model_accounts; CREATE TABLE half (body BLOB);",
            )?;
            for _ in 0..200 {
                tx.execute("INSERT INTO half VALUES (zeroblob(9000))", [])?;
            }
            stops_here()
        }),
    };
    let _ = open_by(Path::new(&root), &steps);
}

/// Starts a real second process on a store. Inputs: the root and where it stops. Output: the
/// process.
fn second_process(root: &Path, stop: &str) -> std::process::Child {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "store::tests::copies::a_second_process_that_changes_a_store",
        ])
        .arg("--nocapture")
        .env(ROOT_ENV, root)
        .env(STOP_ENV, stop)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    kernel_processes::spawn_gate::spawn(&mut command).unwrap()
}

/// Starts a real second process on a store and waits until it is where it stops. Inputs: the
/// root and the stop. Output: the process.
fn stopped_at(root: &Path, stop: &str) -> std::process::Child {
    use std::io::{BufRead as _, BufReader};
    let mut child = second_process(root, stop);
    let said = BufReader::new(child.stdout.as_mut().unwrap());
    let reached = said
        .lines()
        .map_while(Result::ok)
        .any(|line| line.ends_with("stopped here"));
    if !reached {
        ended(child);
        panic!("the second process never came to its stop");
    }
    child
}

/// Kills a second process.
fn ended(mut child: std::process::Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_store_another_process_holds_is_refused_until_that_process_ends() {
    let root = old_store(&[steps::SHAPE_1]);
    let holder = stopped_at(root.path(), "holding");
    let before = bytes(root.path());
    let refusal = open(root.path()).map(drop);
    let after = bytes(root.path());
    ended(holder);
    assert_eq!(refusal, Err(refused("host_store_held")));
    assert_eq!(after, before);
    assert_eq!(names(root.path()), [""; 0]);
    assert_eq!(number(&open(root.path()).unwrap()), today());
}

/// A step that ends its transaction has changed the store for good, so the copy must outlive
/// the panic it raises.
#[test]
fn a_step_that_ends_its_transaction_panics_and_its_copy_stays() {
    let root = old_store(&[steps::SHAPE_1]);
    let held = everything(&Connection::open(store_of(root.path())).unwrap());
    let steps = and_then(|tx| tx.execute_batch("DELETE FROM model_accounts; COMMIT;"));
    let opened = std::panic::catch_unwind(|| open_by(root.path(), &steps).map(drop));
    assert!(opened.is_err(), "{opened:?}");
    let copy = Connection::open(only_copy(root.path())).unwrap();
    assert_eq!(everything(&copy), held);
}

#[test]
#[should_panic(expected = "count up from 1")]
fn steps_that_skip_a_version_panic() {
    let mut steps = steps::STEPS.to_vec();
    steps.push(Step {
        to: today() + 2,
        run: |_| Ok(()),
    });
    steps::newest(&steps);
}

#[test]
#[should_panic(expected = "at least one version")]
fn no_steps_at_all_panic() {
    steps::newest(&[]);
}

#[cfg(unix)]
#[test]
fn a_kill_between_the_copy_and_the_change_or_within_it_loses_nothing() {
    for stop in ["before", "within"] {
        let root = old_store(&[steps::SHAPE_1]);
        let held = everything(&Connection::open(store_of(root.path())).unwrap());
        for _ in 0..2 {
            ended(stopped_at(root.path(), stop));
            assert_eq!(names(root.path()), ["unfinished.db"], "{stop}");
        }
        let left = Connection::open(store_of(root.path())).unwrap();
        assert_eq!((number(&left), &everything(&left)), (0, &held), "{stop}");
        drop(left);
        let db = open(root.path()).unwrap();
        assert_eq!(number(&db), today(), "{stop}");
        keeps(&db, &held);
        let copy = Connection::open(only_copy(root.path())).unwrap();
        assert_eq!(everything(&copy), held, "{stop}");
    }
}

/// Kills a second process while it copies a store, at a moment its copy is being written.
/// Input: the root. Output: whether the copy was left part written.
#[cfg(unix)]
fn killed_while_copying(root: &Path) -> bool {
    let copy = folder(root).join("unfinished.db");
    let journal = folder(root).join("unfinished.db-journal");
    let mut child = second_process(root, "nowhere");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let writing = || journal.exists() && fs::metadata(&copy).is_ok_and(|copy| copy.len() > 0);
    while !writing() && child.try_wait().unwrap().is_none() {
        assert!(std::time::Instant::now() < until, "no copy was started");
        std::thread::yield_now();
    }
    ended(child);
    journal.exists()
}

#[cfg(unix)]
#[test]
fn a_kill_while_the_copy_is_written_leaves_the_store_and_the_next_open_replaces_the_part() {
    let landed = (0..20).any(|_| {
        let root = old_store(&[steps::SHAPE_1]);
        let db = Connection::open(store_of(root.path())).unwrap();
        for cursor in 100..164 {
            db.execute(
                "INSERT INTO events VALUES (?1, zeroblob(1048576))",
                [cursor],
            )
            .unwrap();
        }
        let held = everything(&db);
        drop(db);
        if !killed_while_copying(root.path()) {
            return false;
        }
        let left = Connection::open(store_of(root.path())).unwrap();
        assert!(number(&left) == 0 && everything(&left) == held);
        drop(left);
        let db = open(root.path()).unwrap();
        assert_eq!(number(&db), today());
        keeps(&db, &held);
        let copy = Connection::open(only_copy(root.path())).unwrap();
        assert!(everything(&copy) == held);
        true
    });
    assert!(landed, "no kill came while a copy was being written");
}

#[cfg(unix)]
#[test]
fn a_kill_between_naming_the_copy_and_the_commit_leaves_the_store_and_one_copy() {
    let root = old_store(&[steps::SHAPE_1]);
    let held = everything(&Connection::open(store_of(root.path())).unwrap());
    for _ in 0..3 {
        ended(stopped_at(root.path(), "named"));
        only_copy(root.path());
    }
    let left = Connection::open(store_of(root.path())).unwrap();
    assert_eq!((number(&left), &everything(&left)), (0, &held));
    drop(left);
    let db = open(root.path()).unwrap();
    assert_eq!(number(&db), today());
    keeps(&db, &held);
    let copy = Connection::open(only_copy(root.path())).unwrap();
    assert_eq!(everything(&copy), held);
}

#[cfg(unix)]
#[test]
fn a_kill_after_the_change_is_committed_keeps_the_change_and_its_copy() {
    let root = old_store(&[steps::SHAPE_1]);
    let held = everything(&Connection::open(store_of(root.path())).unwrap());
    ended(stopped_at(root.path(), "after"));
    let db = open(root.path()).unwrap();
    assert_eq!(number(&db), today());
    keeps(&db, &held);
    let copy = Connection::open(only_copy(root.path())).unwrap();
    assert_eq!(everything(&copy), held);
}

#[cfg(unix)]
#[test]
fn a_second_process_without_the_instance_lock_is_refused_during_a_change_and_makes_no_copy() {
    use std::io::Write as _;
    let root = old_store(&[steps::SHAPE_1]);
    let held = everything(&Connection::open(store_of(root.path())).unwrap());
    let mut first = stopped_at(root.path(), "named, then on");
    let named = names(root.path());
    let refusal = open(root.path()).map(drop);
    let after = names(root.path());
    first.stdin.take().unwrap().write_all(b"go\n").unwrap();
    let first = first.wait_with_output().unwrap();
    assert!(first.status.success(), "{first:?}");
    assert_eq!(refusal, Err(refused("host_store_held")));
    assert_eq!(after, named);
    let db = open(root.path()).unwrap();
    assert_eq!(number(&db), today());
    assert_eq!(names(root.path()), named);
    let copy = Connection::open(only_copy(root.path())).unwrap();
    assert_eq!(everything(&copy), held);
}
