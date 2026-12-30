use super::super::{open, open_by, refused, steps, steps::Step};
use super::old::{bytes, everything, number, old_store, store_of};
use rusqlite::{Connection, Transaction};
use std::fs;
use std::path::{Path, PathBuf};

const ADOPT: Step = Step {
    to: 1,
    run: steps::STEPS[0].run,
};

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
    drop(
        open_by(
            root.path(),
            &[
                ADOPT,
                Step {
                    to: 2,
                    run: forgets_accounts,
                },
            ],
        )
        .unwrap(),
    );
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
fn a_failed_change_leaves_no_copy() {
    let root = old_store(&[steps::SHAPE_1]);
    let fails = [
        ADOPT,
        Step {
            to: 2,
            run: |tx| tx.execute_batch("nonsense"),
        },
    ];
    for _ in 0..3 {
        let refusal = open_by(root.path(), &fails).map(drop).unwrap_err();
        assert_eq!(refusal, refused("host_store_upgrade"));
        assert_eq!(names(root.path()), Vec::<String>::new());
    }
}

/// Makes a store look like one no build has numbered.
fn unnumber(root: &Path) {
    let db = Connection::open(store_of(root)).unwrap();
    db.pragma_update(None, "user_version", 0).unwrap();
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
    for _ in 0..3 {
        drop(open(root.path()).unwrap());
        unnumber(root.path());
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

/// Opens an old store that must stay as it is for want of a copy. Input: the root.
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

/// The second process of the rows below: it changes an old store as [`open`] does, and stops
/// where it is told. It does nothing when no row started it.
#[test]
fn a_second_process_that_changes_a_store() {
    let Some(root) = std::env::var_os(ROOT_ENV) else {
        return;
    };
    let before = Step {
        to: 1,
        run: |_| stops_here(),
    };
    let within = Step {
        to: 2,
        run: |tx| {
            tx.execute_batch(
                "PRAGMA cache_size = 1; DELETE FROM model_accounts; CREATE TABLE half (body BLOB);",
            )?;
            for _ in 0..200 {
                tx.execute("INSERT INTO half VALUES (zeroblob(9000))", [])?;
            }
            stops_here()
        },
    };
    let steps = match std::env::var(STOP_ENV).as_deref() {
        Ok("before") => vec![before],
        _ => vec![ADOPT, within],
    };
    let _ = open_by(Path::new(&root), &steps);
}

/// Kills a real process while it changes a store. Inputs: the root and where it stops.
#[cfg(unix)]
fn killed_while_changing(root: &Path, stop: &str) {
    use std::io::{BufRead as _, BufReader};
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "store::tests::copies::a_second_process_that_changes_a_store",
        ])
        .arg("--nocapture")
        .env(ROOT_ENV, root)
        .env(STOP_ENV, stop)
        .stdout(std::process::Stdio::piped());
    let mut child = kernel_processes::spawn_gate::spawn(&mut command).unwrap();
    let said = BufReader::new(child.stdout.take().unwrap());
    let reached = said
        .lines()
        .map_while(Result::ok)
        .any(|line| line.ends_with("stopped here"));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(reached, "the second process never came to its stop");
}

#[cfg(unix)]
#[test]
fn a_kill_between_the_copy_and_the_change_or_within_it_loses_nothing() {
    for stop in ["before", "within"] {
        let root = old_store(&[steps::SHAPE_1]);
        let held = everything(&Connection::open(store_of(root.path())).unwrap());
        for _ in 0..2 {
            killed_while_changing(root.path(), stop);
            assert_eq!(names(root.path()), ["unfinished.db"], "{stop}");
        }
        let left = Connection::open(store_of(root.path())).unwrap();
        assert_eq!((number(&left), &everything(&left)), (0, &held), "{stop}");
        drop(left);
        let db = open(root.path()).unwrap();
        assert_eq!((number(&db), &everything(&db)), (1, &held), "{stop}");
        let copy = Connection::open(only_copy(root.path())).unwrap();
        assert_eq!(everything(&copy), held, "{stop}");
    }
}
