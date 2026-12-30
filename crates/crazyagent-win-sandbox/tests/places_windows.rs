#![cfg(windows)]

use crazyagent_win_sandbox::dacl::{DRIVE_ROOT_RIGHTS, with_allow};
use crazyagent_win_sandbox::places::{CAPABILITY, CAPABILITY_NAME, Kind, same_entries};
use crazyagent_win_sandbox::profile::{BoundaryProfile, Capability, check_path};
use crazyagent_win_sandbox::{Place, closed_to_agents, container_sid, elevated, fixed_drives};
use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::{
    CreateRestrictedToken, DACL_SECURITY_INFORMATION, DeriveCapabilitySidsFromName,
    GetKernelObjectSecurity, GetLengthSid, ImpersonateLoggedOnUser, LUA_TOKEN, PSID, RevertToSelf,
    SetKernelObjectSecurity, TOKEN_ALL_ACCESS,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const HELPER: &str = env!("CARGO_BIN_EXE_crazyagent-win-boundary");
const GIT: &str = r"C:\Program Files\Git\cmd\git.exe";
const ASK: &str = "CRAZYAGENT_TEST_ASK_PLACES";
const BACKUP: u32 = 0x0200_0000;
const READ_CONTROL: u32 = 0x0002_0000;
const WRITE_DAC: u32 = 0x0004_0000;
const LIST_FOLDER: u32 = 1;
/// The part of a descriptor before its lists: revision, control bits and four offsets.
const HEAD: usize = 20;

/// Lets one row at a time change this computer, whichever process it runs in. Output: the held
/// lock.
fn alone() -> File {
    assert!(elevated().unwrap(), "these rows need an administrator");
    let lock = File::create(std::env::temp_dir().join("crazyagent-places-rows.lock")).unwrap();
    lock.lock().unwrap();
    lock
}

/// Every place of the step on this computer. Output: the places.
fn places() -> Vec<Place> {
    let mut all = vec![
        Place::null_device(),
        Place::mount_manager(),
        Place::users_folder().unwrap(),
    ];
    let drives = fixed_drives();
    assert!(!drives.is_empty(), "this computer has a fixed drive");
    all.extend(drives);
    all
}

/// The places, opened, and closed again when the row ends in any way.
struct Opened(Vec<Place>);

impl Opened {
    fn new() -> Self {
        let opened = Self(places());
        for place in &opened.0 {
            assert!(place.open().unwrap(), "{place:?} was open before the step");
        }
        opened
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        for place in &self.0 {
            let _ = place.close();
        }
    }
}

fn flags(path: &str) -> u32 {
    if path.starts_with(r"\\.\") { 0 } else { BACKUP }
}

/// An object's control bits and access list, read by this test's own code. Relies on the buffer
/// being writable for the size passed. Input: the object's path. Output: both.
fn list(path: &str) -> (u16, Vec<u8>) {
    let object = OpenOptions::new()
        .access_mode(READ_CONTROL)
        .custom_flags(flags(path))
        .open(path)
        .unwrap();
    let mut words = vec![0_u32; 16 * 1024];
    let mut size = 0;
    // SAFETY: the object is open and the buffer is writable for the size passed.
    let read = unsafe {
        GetKernelObjectSecurity(
            object.as_raw_handle(),
            DACL_SECURITY_INFORMATION,
            words.as_mut_ptr().cast(),
            (words.len() * 4) as u32,
            &mut size,
        )
    };
    assert_ne!(read, 0, "{path}: {}", std::io::Error::last_os_error());
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    let start = u32::from_le_bytes(bytes[16..HEAD].try_into().unwrap()) as usize;
    assert!(start >= HEAD, "{path} has a list");
    let length = usize::from(u16::from_le_bytes([bytes[start + 2], bytes[start + 3]]));
    (
        u16::from_le_bytes([bytes[2], bytes[3]]),
        bytes[start..start + length].to_vec(),
    )
}

/// Puts one entry on a folder itself for one container, as the app does for the user's own
/// folders above a project. Relies on the descriptor being whole and aligned. Inputs: the folder
/// and the container's SID.
fn seen_by(folder: &Path, sid: &[u8]) {
    let path = folder.to_str().unwrap();
    let (control, before) = list(path);
    let Some(after) = with_allow(&before, sid, DRIVE_ROOT_RIGHTS).unwrap() else {
        return;
    };
    let kept = control & 0x1400;
    let asked = if control & 0x0400 == 0 { 0 } else { 0x0100 };
    let mut bytes = vec![1, 0];
    bytes.extend((0x8004 | kept | asked).to_le_bytes());
    bytes.extend([0; 12]);
    bytes.extend((HEAD as u32).to_le_bytes());
    bytes.extend(&after);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let words: Vec<u32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    let object = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC)
        .custom_flags(BACKUP)
        .open(path)
        .unwrap();
    // SAFETY: the object is open to change its list, and the aligned descriptor outlives the call.
    let written = unsafe {
        SetKernelObjectSecurity(
            object.as_raw_handle(),
            DACL_SECURITY_INFORMATION,
            words.as_ptr().cast_mut().cast(),
        )
    };
    assert_ne!(written, 0, "{path}: {}", std::io::Error::last_os_error());
}

/// One agent's folders below this user's own folder, and its box.
struct Agent {
    root: tempfile::TempDir,
    project: PathBuf,
    home: PathBuf,
    profile: PathBuf,
}

impl Agent {
    fn new(container: &str, capabilities: Vec<Capability>) -> Self {
        let user = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
        let root = tempfile::tempdir_in(&user).unwrap();
        let [project, home, tmp, grants] =
            ["project", "home", "tmp", "grants"].map(|name| root.path().join(name));
        for folder in [&project, &home, &tmp, &grants] {
            fs::create_dir(folder).unwrap();
        }
        let text = |path: &Path| {
            let text = path.to_str().unwrap().to_owned();
            assert_eq!(check_path(&text), Ok(()), "{text}");
            text
        };
        let profile = root.path().join("agent.profile");
        let words = BoundaryProfile {
            container: container.into(),
            capabilities,
            read_roots: Vec::new(),
            write_roots: vec![text(&project), text(&home), text(&tmp)],
            guarded: Vec::new(),
            active_processes: 32,
            grants: text(&grants),
        };
        fs::write(&profile, words.encode().unwrap()).unwrap();
        let agent = Self {
            root,
            project,
            home,
            profile,
        };
        let first = agent.runs(&system("cmd.exe"), &["/d", "/c", "exit 0"]);
        assert!(first.status.success(), "{first:?}");
        let sid = container_sid(container).unwrap();
        seen_by(&user, &sid);
        seen_by(agent.root.path(), &sid);
        agent
    }

    fn command(&self, program: &str, args: &[&str]) -> Command {
        let tmp = self.root.path().join("tmp");
        let mut command = Command::new(HELPER);
        command
            .arg("--profile")
            .arg(&self.profile)
            .arg("--")
            .arg(program)
            .args(args)
            .current_dir(&self.project)
            .envs([("HOME", &self.home), ("USERPROFILE", &self.home)])
            .envs([("TEMP", &tmp), ("TMP", &tmp)])
            .envs([
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", "safe.directory"),
                ("GIT_CONFIG_VALUE_0", "*"),
                ("GIT_AUTHOR_NAME", "Row"),
                ("GIT_AUTHOR_EMAIL", "row@example.invalid"),
                ("GIT_COMMITTER_NAME", "Row"),
                ("GIT_COMMITTER_EMAIL", "row@example.invalid"),
            ])
            .stdin(Stdio::null());
        command
    }

    fn runs(&self, program: &str, args: &[&str]) -> Output {
        self.command(program, args).output().unwrap()
    }

    /// Whether git makes a repository and a commit in the project, asked of a git outside the
    /// box. Output: the answer and what git said.
    fn commits(&self) -> (bool, String) {
        let made = self.runs(GIT, &["init", "-q", "."]);
        let kept = self.runs(GIT, &["commit", "-q", "--allow-empty", "-m", "first"]);
        let said = format!("{made:?} {kept:?}");
        let count = Command::new(GIT)
            .args(["-c", "safe.directory=*", "rev-list", "--count", "HEAD"])
            .current_dir(&self.project)
            .env("GIT_CEILING_DIRECTORIES", self.root.path())
            .output()
            .unwrap();
        let one = String::from_utf8_lossy(&count.stdout).trim() == "1";
        (made.status.success() && kept.status.success() && one, said)
    }

    /// Asks each object for rights from inside the box, with this test's own program. Input: the
    /// rights and paths. Output: for each whether Windows gave them.
    fn asks(&self, wanted: &[(u32, String)]) -> Vec<bool> {
        let program = self.home.join("ask.exe");
        if !program.is_file() {
            fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        }
        let line: Vec<String> = wanted
            .iter()
            .map(|(rights, path)| format!("{rights}|{path}"))
            .collect();
        let args = ["asked_from_inside", "--exact", "--nocapture"];
        let done = self
            .command(program.to_str().unwrap(), &args)
            .env(ASK, line.join(";"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stdout).into_owned();
        println!("{said}");
        let answers: Vec<bool> = said
            .lines()
            .filter_map(|line| line.split_once("ASKED "))
            .map(|(_, answer)| answer.starts_with("given"))
            .collect();
        assert_eq!(answers.len(), wanted.len(), "{done:?}");
        answers
    }
}

fn system(program: &str) -> String {
    format!(
        r"{}\System32\{program}",
        std::env::var("SystemRoot").unwrap()
    )
}

/// The program [`Agent::asks`] starts in the box; without its variable it does nothing. A
/// refusal counts only as access denied, so an object that is missing is never one.
#[test]
fn asked_from_inside() {
    let Ok(line) = std::env::var(ASK) else {
        return;
    };
    println!();
    for wanted in line.split(';') {
        let (rights, path) = wanted.split_once('|').unwrap();
        let opened = OpenOptions::new()
            .access_mode(rights.parse().unwrap())
            .custom_flags(flags(path))
            .open(path);
        match opened {
            Ok(_) => println!("ASKED given {path}"),
            Err(error) if error.raw_os_error() == Some(5) => println!("ASKED refused {path}"),
            Err(error) => println!("{path}: {error}"),
        }
    }
}

/// Windows derives the identifier of our capability from its name; the constant is that one.
#[test]
fn the_capability_is_the_one_windows_derives() {
    let name: Vec<u16> = CAPABILITY_NAME.encode_utf16().chain([0]).collect();
    let (mut groups, mut own): (*mut PSID, *mut PSID) =
        (std::ptr::null_mut(), std::ptr::null_mut());
    let (mut group_count, mut own_count) = (0, 0);
    // SAFETY: the name is zero-terminated, the answers outlive the call, and the identifiers
    // read are those Windows counted; the row leaves the blocks to the end of the process.
    let derived = unsafe {
        let done = DeriveCapabilitySidsFromName(
            name.as_ptr(),
            &mut groups,
            &mut group_count,
            &mut own,
            &mut own_count,
        );
        assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
        assert_eq!(own_count, 1);
        let sid = *own;
        let bytes = std::slice::from_raw_parts(sid.cast::<u8>(), GetLengthSid(sid) as usize);
        let bytes = bytes.to_vec();
        LocalFree(sid);
        bytes
    };
    assert_eq!(derived, CAPABILITY);
}

/// The same box, project and git: no commit while the four places are closed, one after the
/// step, and none again without the capability or once the places are closed.
#[test]
#[ignore = "changes access lists of this computer and takes them back; needs an administrator"]
fn git_makes_a_commit_in_a_project_under_the_users_folder_only_after_the_step() {
    let _alone = alone();
    let ours = || vec![Capability::AgentPlaces];
    let (before, said) = Agent::new("crazyagent.test.places.before", ours()).commits();
    assert!(!before, "{said}");
    let opened = Opened::new();
    let (after, said) = Agent::new("crazyagent.test.places.after", ours()).commits();
    assert!(after, "{said}");
    let (without, said) = Agent::new("crazyagent.test.places.without", Vec::new()).commits();
    assert!(!without, "{said}");
    drop(opened);
    let (closed, said) = Agent::new("crazyagent.test.places.closed", ours()).commits();
    assert!(!closed, "{said}");
}

/// Each place answers our box alone, and only for what the table names; the list of each differs
/// from the one before by our entry, a second run changes nothing, and closing gives the first
/// list back.
#[test]
#[ignore = "changes access lists of this computer and takes them back; needs an administrator"]
fn an_entry_for_our_capability_lets_no_other_container_in() {
    let _alone = alone();
    let ours = Agent::new("crazyagent.test.places.ours", vec![Capability::AgentPlaces]);
    let bare = Agent::new("crazyagent.test.places.bare", Vec::new());
    let other = Agent::new(
        "crazyagent.test.places.other",
        vec![Capability::InternetClient],
    );
    let drive = std::env::var("SystemDrive").unwrap();
    let wanted: Vec<(u32, String)> = [
        (Kind::NullDevice, r"\\.\NUL".to_owned()),
        (Kind::MountManager, r"\\.\MountPointManager".to_owned()),
        (Kind::UsersFolder, format!(r"{drive}\Users")),
        (Kind::DriveRoot, format!(r"{drive}\")),
    ]
    .map(|(kind, path)| (kind.opening().rights, path))
    .to_vec();
    let contents = [
        (DRIVE_ROOT_RIGHTS | LIST_FOLDER, format!(r"{drive}\Users")),
        (DRIVE_ROOT_RIGHTS, format!(r"{drive}\Users\Default")),
    ];
    let closed = vec![false; 4];
    for agent in [&ours, &bare, &other] {
        assert_eq!(agent.asks(&wanted), closed);
    }
    let all = places();
    let before: Vec<(u16, Vec<u8>)> = all.iter().map(|place| list(place.path())).collect();
    assert_eq!(
        closed_to_agents([]).as_deref(),
        Some("the null device"),
        "the first closed place is named"
    );

    let opened = Opened::new();
    for (place, (control, first)) in all.iter().zip(&before) {
        let (now, second) = list(place.path());
        assert_eq!(now, *control, "{place:?}");
        let wanted = place.kind().opened(first).unwrap().unwrap();
        assert!(same_entries(&second, &wanted), "{place:?}");
        assert!(place.is_open().unwrap());
        assert!(!place.open().unwrap(), "a second run changes nothing");
        assert_eq!(list(place.path()), (now, second));
    }
    assert_eq!(closed_to_agents([ours.project.as_path()]), None);
    assert_eq!(ours.asks(&wanted), vec![true; 4]);
    assert_eq!(ours.asks(&contents), vec![false; 2]);
    assert_eq!(bare.asks(&wanted), closed);
    assert_eq!(other.asks(&wanted), closed);

    drop(opened);
    for (place, (control, first)) in all.iter().zip(&before) {
        let (now, last) = list(place.path());
        assert_eq!(now, *control, "{place:?}");
        assert!(same_entries(&last, first), "{place:?}");
        assert!(!place.close().unwrap(), "a second removal changes nothing");
    }
    assert_eq!(ours.asks(&wanted), closed);
}

/// The host runs without an administrator's rights and still reads whether each place is open,
/// but can change none of them.
#[test]
#[ignore = "changes access lists of this computer and takes them back; needs an administrator"]
fn an_ordinary_run_reads_whether_the_places_are_open_and_changes_none() {
    let _alone = alone();
    let opened = Opened::new();
    let mut token = std::ptr::null_mut();
    let mut lowered = std::ptr::null_mut();
    // SAFETY: the process handle is this process's own, and both answers outlive their calls;
    // each token is then owned here alone.
    let (_token, lowered) = unsafe {
        assert_ne!(
            OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token),
            0
        );
        let done = CreateRestrictedToken(
            token,
            LUA_TOKEN,
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            &mut lowered,
        );
        assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
        (
            OwnedHandle::from_raw_handle(token),
            OwnedHandle::from_raw_handle(lowered),
        )
    };
    // SAFETY: the token is live; the thread takes its own rights back below.
    assert_ne!(
        unsafe { ImpersonateLoggedOnUser(lowered.as_raw_handle()) },
        0
    );
    let closed = closed_to_agents([]);
    let read: Vec<_> = opened.0.iter().map(Place::is_open).collect();
    let changed: Vec<_> = opened.0.iter().map(Place::close).collect();
    // SAFETY: the call takes nothing and ends what this thread began.
    assert_ne!(unsafe { RevertToSelf() }, 0);
    assert_eq!(closed, None);
    assert!(read.iter().all(|read| *read == Ok(true)), "{read:?}");
    assert!(changed.iter().all(Result::is_err), "{changed:?}");
}

/// Which of the four places git needs when it is told its repository, as the app tells the git
/// it runs for the owner: the same commands with one place closed at a time. Only the null
/// device is certain; the row prints the others.
#[test]
#[ignore = "changes access lists of this computer and takes them back; needs an administrator"]
fn git_told_its_repository_still_needs_the_null_device() {
    let _alone = alone();
    let opened = Opened::new();
    let tried = |name: &str| {
        let agent = Agent::new(name, vec![Capability::AgentPlaces]);
        let made = Command::new(GIT)
            .args(["init", "-q", "."])
            .current_dir(&agent.project)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        [
            &["--version"][..],
            &["status", "--porcelain"],
            &["add", "-A"],
            &["commit", "-q", "--allow-empty", "-m", "first"],
            &["update-ref", "refs/heads/second", "HEAD"],
            &["init", "-q", "."],
        ]
        .map(|args| {
            let mut command = agent.command(GIT, args);
            if args[0] != "init" {
                command.envs([("GIT_DIR", ".git"), ("GIT_WORK_TREE", ".")]);
            }
            let done = command.output().unwrap();
            let said = String::from_utf8_lossy(&done.stderr)
                .trim()
                .replace('\n', " | ");
            println!("GIT {name} {args:?} exit={:?} {said}", done.status.code());
            done.status.success()
        })
    };
    assert_eq!(tried("crazyagent.test.git.all"), [true; 6]);
    let kinds = [
        (Kind::NullDevice, "crazyagent.test.git.null"),
        (Kind::MountManager, "crazyagent.test.git.mounts"),
        (Kind::UsersFolder, "crazyagent.test.git.users"),
        (Kind::DriveRoot, "crazyagent.test.git.roots"),
    ];
    for (kind, name) in kinds {
        let closed: Vec<&Place> = opened
            .0
            .iter()
            .filter(|place| place.kind() == kind)
            .collect();
        for place in &closed {
            assert!(place.close().unwrap());
        }
        let worked = tried(name);
        for place in &closed {
            assert!(place.open().unwrap());
        }
        if kind == Kind::NullDevice {
            assert_eq!(worked, [false; 6]);
        }
    }
}
