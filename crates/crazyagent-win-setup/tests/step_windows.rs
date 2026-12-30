#![cfg(windows)]

use crazyagent_win_sandbox::private::user_sid;
use crazyagent_win_sandbox::{Place, administrators_only, elevated, fixed_drives};
use crazyagent_win_setup::{task, text};
use std::fs::File;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const SETUP: &str = env!("CARGO_BIN_EXE_crazyagent-agent-setup");
const KEY: &str = r"HKLM\SOFTWARE\CrazyAgent Agent Access";
/// An account that is on no computer.
const OTHER: &str = "S-1-5-21-1-2-3-1001";
const DONE: Option<i32> = Some(0);
const FAILED: Option<i32> = Some(1);
const NEEDED: Option<i32> = Some(3);
const TASK_ENDS: Duration = Duration::from_secs(120);

/// One row at a time changes this computer. When it ends in any way the step is taken back.
struct Alone {
    _lock: File,
}

impl Alone {
    fn new() -> Self {
        assert!(elevated().unwrap(), "these rows need an administrator");
        let lock = File::create(std::env::temp_dir().join("crazyagent-places-rows.lock")).unwrap();
        lock.lock().unwrap();
        assert!(nothing_is_left(), "an earlier step is on this computer");
        Self { _lock: lock }
    }
}

impl Drop for Alone {
    fn drop(&mut self) {
        if access().is_file() {
            for account in [OTHER, &me()] {
                let _ = Command::new(access()).args(["withdraw", account]).output();
            }
        }
    }
}

fn me() -> String {
    text::account(&user_sid().unwrap()).unwrap()
}

fn access() -> PathBuf {
    PathBuf::from(r"C:\Program Files\CrazyAgent Agent Access\crazyagent-agent-access.exe")
}

fn runs(program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Output {
    let done = Command::new(program).args(args).output().unwrap();
    println!(
        "{args:?}: {:?} {}{}",
        done.status.code(),
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    done
}

fn setup(args: &[&str]) -> Option<i32> {
    runs(SETUP, args).status.code()
}

fn places() -> Vec<Place> {
    let mut all = vec![
        Place::null_device(),
        Place::mount_manager(),
        Place::users_folder().unwrap(),
    ];
    all.extend(fixed_drives());
    all
}

fn open() -> Vec<bool> {
    places()
        .iter()
        .map(|place| place.is_open().unwrap())
        .collect()
}

fn tasks(args: &[&str]) -> Output {
    let root = std::env::var("SystemRoot").unwrap();
    runs(format!(r"{root}\System32\schtasks.exe"), args)
}

/// The start-up task as Windows gives it back, none when there is none.
fn set_task() -> Option<String> {
    let found = tasks(&["/Query", "/TN", task::NAME, "/XML"]);
    found
        .status
        .success()
        .then(|| String::from_utf8_lossy(&found.stdout).replace('\0', ""))
}

fn record() -> Option<String> {
    let found = runs("reg", &["query", KEY, "/reg:64"]);
    found
        .status
        .success()
        .then(|| String::from_utf8_lossy(&found.stdout).into_owned())
}

/// The lists of the two folders and of the lasting program, as Windows prints them.
fn lists() -> Vec<String> {
    let folder = access().parent().unwrap().to_owned();
    [
        PathBuf::from(r"C:\"),
        PathBuf::from(r"C:\Users"),
        folder,
        access(),
    ]
    .iter()
    .map(|path| {
        let shown = runs("icacls", &[path.to_str().unwrap()]);
        assert!(shown.status.success());
        String::from_utf8_lossy(&shown.stdout).into_owned()
    })
    .collect()
}

fn nothing_is_left() -> bool {
    let closed = open().iter().all(|open| !open);
    closed && set_task().is_none() && record().is_none() && !access().exists()
}

/// The whole life of the step: needed, done with one approval, the same after a second run, kept
/// while another account uses it, and gone with the last one.
#[test]
#[ignore = "installs the step on this computer and takes it back; needs an administrator"]
fn the_step_is_done_once_and_leaves_nothing_after_the_last_account() {
    let _alone = Alone::new();
    let me = me();
    assert_eq!(setup(&["needed"]), NEEDED);
    assert_eq!(setup(&["offer"]), DONE);
    assert!(open().iter().all(|open| *open), "{:?}", places());
    assert_eq!(setup(&["needed"]), DONE);
    administrators_only(&access()).unwrap();
    let task = set_task().unwrap();
    assert!(task.contains(access().to_str().unwrap()), "{task}");
    assert!(task.contains("<Arguments>devices</Arguments>"), "{task}");
    assert!(task.contains("<UserId>S-1-5-18</UserId>"), "{task}");
    assert!(record().unwrap().contains(&me));

    let first = (lists(), record(), set_task());
    assert_eq!(setup(&["place", &me]), DONE);
    assert_eq!((lists(), record(), set_task()), first, "a second run");

    assert_eq!(setup(&["place", OTHER]), DONE);
    assert_eq!(runs(access(), &["leave"]).status.code(), DONE);
    assert!(open().iter().all(|open| *open));
    assert!(set_task().is_some() && !record().unwrap().contains(&me));
    assert_eq!(setup(&["needed"]), NEEDED);

    assert_eq!(runs(access(), &["withdraw", OTHER]).status.code(), DONE);
    assert!(nothing_is_left());
}

/// Stands in for a restart, which this computer cannot do in a row: the two device entries are
/// taken away as Windows does, and the task, started by Windows' own service, sets them again.
#[test]
#[ignore = "installs the step on this computer and takes it back; needs an administrator"]
fn the_start_up_task_opens_the_two_devices_again() {
    let _alone = Alone::new();
    assert_eq!(setup(&["place", &me()]), DONE);
    let devices = [Place::null_device(), Place::mount_manager()];
    for device in &devices {
        assert!(device.close().unwrap());
    }
    assert!(tasks(&["/Run", "/TN", task::NAME]).status.success());
    let ends = Instant::now() + TASK_ENDS;
    while !devices.iter().all(|device| device.is_open().unwrap()) {
        assert!(Instant::now() < ends, "the task did not open the devices");
        tasks(&["/Query", "/TN", task::NAME, "/V", "/FO", "LIST"]);
    }
}

/// A step that lost some of its parts is needed again and repaired by the next run, and one that
/// is only half there is still taken back whole.
#[test]
#[ignore = "installs the step on this computer and takes it back; needs an administrator"]
fn a_half_done_step_is_repaired_by_the_next_run_and_by_the_removal() {
    let _alone = Alone::new();
    let me = me();
    let half = || {
        assert_eq!(setup(&["place", &me]), DONE);
        assert!(Place::users_folder().unwrap().close().unwrap());
        let deleted = tasks(&["/Delete", "/TN", task::NAME, "/F"]);
        assert!(deleted.status.success());
        assert_eq!(setup(&["needed"]), NEEDED);
    };
    half();
    assert_eq!(setup(&["place", &me]), DONE);
    assert!(open().iter().all(|open| *open) && set_task().is_some());
    half();
    assert_eq!(runs(access(), &["leave"]).status.code(), DONE);
    assert!(nothing_is_left());
}

/// Words the programs do not know, and accounts that are not a person's, change nothing.
#[test]
#[ignore = "asks the programs on this computer; needs an administrator"]
fn a_run_with_other_words_changes_nothing() {
    let _alone = Alone::new();
    for args in [&["place", "S-1-5-18"][..], &["place"], &["devices"], &[]] {
        assert_eq!(setup(args), FAILED, "{args:?}");
        assert!(nothing_is_left(), "{args:?}");
    }
}
