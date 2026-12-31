#![cfg(windows)]

use crazyagent_win_sandbox::private::user_sid;
use crazyagent_win_sandbox::{Place, administrators_only, elevated, fixed_drives};
use crazyagent_win_setup::{task, text};
use std::fs::File;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SETUP: &str = env!("CARGO_BIN_EXE_crazyagent-agent-setup");
const KEY: &str = r"HKLM\SOFTWARE\CrazyAgent Agent Access";
/// An account of another computer, which this one can only fail to reach.
const OTHER: &str = "S-1-5-21-1-2-3-1001";
const DONE: Option<i32> = Some(0);
const FAILED: Option<i32> = Some(1);
const NEEDED: Option<i32> = Some(3);
const OTHERS: Option<i32> = Some(5);
const AWAY: Option<i32> = Some(6);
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

/// A second Windows account of this computer, made for one row and deleted with it.
struct Second {
    sid: String,
}

impl Second {
    const NAME: &str = "crazyagent-row";
    /// A number this computer gave no account.
    const NEVER_MADE: u32 = 3_999_999_999;

    fn new() -> Self {
        let _ = Self::net(&["/delete"]);
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let password = format!("Aa1!{:08x}", since.subsec_nanos());
        let made = Self::net(&[&password, "/add"]);
        assert!(made.status.success(), "{made:?}");
        let root = std::env::var("SystemRoot").unwrap();
        let asked = format!(
            "(New-Object Security.Principal.NTAccount($env:COMPUTERNAME, '{}'))\
             .Translate([Security.Principal.SecurityIdentifier]).Value",
            Self::NAME
        );
        let found = runs(
            format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe"),
            &["-NoProfile", "-NonInteractive", "-Command", &asked],
        );
        let sid = String::from_utf8(found.stdout).unwrap().trim().to_owned();
        let second = Self { sid };
        assert!(second.sid.starts_with("S-1-5-21-"), "{}", second.sid);
        assert_ne!(second.sid, me());
        second
    }

    /// Runs Windows' own account program on this account. Input: the words after its name.
    /// Output: what it answered.
    fn net(args: &[&str]) -> Output {
        let root = std::env::var("SystemRoot").unwrap();
        Command::new(format!(r"{root}\System32\net.exe"))
            .args(["user", Self::NAME])
            .args(args)
            .output()
            .unwrap()
    }

    fn disable(&self) {
        let done = Self::net(&["/active:no"]);
        assert!(done.status.success(), "{done:?}");
    }

    fn delete(&self) {
        let done = Self::net(&["/delete"]);
        assert!(done.status.success(), "{done:?}");
        assert!(!Self::net(&[]).status.success());
    }

    /// An account of the same list that was never made. Output: its identifier.
    fn never_made(&self) -> String {
        let (list, _) = self.sid.rsplit_once('-').unwrap();
        format!("{list}-{}", Self::NEVER_MADE)
    }
}

impl Drop for Second {
    fn drop(&mut self) {
        let _ = Self::net(&["/delete"]);
    }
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
    assert_eq!(runs(access(), &["leave"]).status.code(), OTHERS);
    assert_eq!(runs(access(), &["leave"]).status.code(), OTHERS);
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

/// Another Windows account keeps the step while it exists, also when it is disabled, and no
/// longer once it is deleted.
#[test]
#[ignore = "makes and deletes a Windows account on this computer; needs an administrator"]
fn another_account_keeps_the_step_until_it_is_deleted() {
    let _alone = Alone::new();
    let second = Second::new();
    let (me, there, never) = (me(), &second.sid, second.never_made());
    let stays = || {
        for account in [&me, &never, there] {
            assert_eq!(setup(&["place", account]), DONE);
        }
        assert_eq!(runs(access(), &["leave"]).status.code(), OTHERS);
        let left = record().unwrap();
        assert!(left.contains(there), "{left}");
        assert!(!left.contains(&me) && !left.contains(&never), "{left}");
        assert!(open().iter().all(|open| *open) && set_task().is_some());
    };
    stays();
    second.disable();
    stays();
    assert_eq!(setup(&["place", &me]), DONE);
    assert_eq!(
        runs(access(), &["withdraw", there]).status.code(),
        OTHERS,
        "the account that runs this is there too"
    );
    assert!(record().unwrap().contains(&me));
    assert_eq!(setup(&["place", there]), DONE);
    second.delete();
    assert_eq!(runs(access(), &["leave"]).status.code(), DONE);
    assert!(nothing_is_left());
}

/// What a run that stopped while it put the program in its folder leaves is removed with it.
#[test]
#[ignore = "installs the step on this computer and takes it back; needs an administrator"]
fn the_removal_leaves_no_file_of_a_stopped_run() {
    let _alone = Alone::new();
    assert_eq!(setup(&["place", &me()]), DONE);
    let folder = access().parent().unwrap().to_owned();
    for name in ["new.exe", "old-7.exe", "task.xml"] {
        std::fs::write(folder.join(name), "half").unwrap();
    }
    assert_eq!(runs(access(), &["withdraw", &me()]).status.code(), DONE);
    let left: Vec<String> = std::fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    println!("until the next restart: {left:?}");
    assert!(left.iter().all(|name| name == "old-0.exe"), "{left:?}");
}

/// A drive in a file, connected as Windows connects any fixed drive, and disconnected when the
/// row ends in any way.
struct FileDrive {
    folder: PathBuf,
}

impl FileDrive {
    const LETTER: char = 'R';

    fn new() -> Self {
        let folder = std::env::temp_dir().join(format!("crazyagent-drive-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let drive = Self { folder };
        drive.asks(&format!(
            "create vdisk file=\"{0}\" maximum=64 type=expandable\r\nselect vdisk file=\"{0}\"\r\n\
             attach vdisk\r\ncreate partition primary\r\nformat fs=ntfs quick\r\nassign letter={1}\r\n",
            drive.file(),
            Self::LETTER
        ));
        drive
    }

    fn file(&self) -> String {
        self.folder.join("drive.vhdx").display().to_string()
    }

    fn turn(&self, word: &str) {
        self.asks(&format!(
            "select vdisk file=\"{}\"\r\n{word} vdisk\r\n",
            self.file()
        ));
    }

    fn asks(&self, lines: &str) {
        let script = self.folder.join("words.txt");
        std::fs::write(&script, lines).unwrap();
        let done = runs("diskpart", &["/s", script.to_str().unwrap()]);
        assert!(done.status.success());
    }
}

impl Drop for FileDrive {
    fn drop(&mut self) {
        let script = self.folder.join("words.txt");
        let lines = format!(
            "select vdisk file=\"{}\"\r\ndetach vdisk noerr\r\n",
            self.file()
        );
        let _ = std::fs::write(&script, lines);
        let _ = Command::new("diskpart").arg("/s").arg(&script).output();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// A drive that is not connected when the step is taken back is named with what to do, keeps
/// nothing else, and gives its entry back at the next removal.
#[test]
#[ignore = "installs the step on this computer and takes it back; needs an administrator"]
fn a_drive_that_is_not_connected_at_the_removal_is_named() {
    let _alone = Alone::new();
    let drive = FileDrive::new();
    let on_it = || {
        fixed_drives()
            .into_iter()
            .find(|place| place.letter() == Some(FileDrive::LETTER))
    };
    let volume = on_it().expect("the drive in a file is a fixed one");
    assert_eq!(setup(&["place", &me()]), DONE);
    assert!(volume.is_open().unwrap());
    drive.turn("detach");
    assert!(volume.is_open().unwrap_err().gone());
    let removed = runs(access(), &["leave"]);
    assert_eq!(removed.status.code(), AWAY);
    let said = String::from_utf8_lossy(&removed.stderr);
    assert!(said.contains("not connected: R:."), "{said}");
    assert!(nothing_is_left());
    drive.turn("attach");
    assert!(
        volume.is_open().unwrap(),
        "the entry came back with the drive"
    );
    assert_eq!(setup(&["place", &me()]), DONE);
    assert_eq!(runs(access(), &["leave"]).status.code(), DONE);
    assert!(!volume.is_open().unwrap());
    assert!(nothing_is_left());
}
