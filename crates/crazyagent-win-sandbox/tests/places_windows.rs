#![cfg(windows)]

mod agent_windows;

use agent_windows::{Agent, GIT, list, user_folder};
use crazyagent_win_sandbox::dacl::DRIVE_ROOT_RIGHTS;
use crazyagent_win_sandbox::places::{CAPABILITY, CAPABILITY_NAME, Kind, same_entries};
use crazyagent_win_sandbox::profile::Capability;
use crazyagent_win_sandbox::{Place, closed_to_agents, elevated, fixed_drives};
use std::fs::File;
use std::ops::Deref;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Command;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::{
    CreateRestrictedToken, DeriveCapabilitySidsFromName, GetLengthSid, ImpersonateLoggedOnUser,
    LUA_TOKEN, PSID, RevertToSelf, SE_DACL_DEFAULTED, TOKEN_ALL_ACCESS,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const LIST_FOLDER: u32 = 1;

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

/// An agent with a folder of its own directly below this user's, removed when dropped.
struct Placed {
    agent: Agent,
    _top: tempfile::TempDir,
}

impl Placed {
    fn new(container: &str, capabilities: Vec<Capability>) -> Self {
        let top = user_folder();
        let grants = top.path().join("grants");
        let agent = Agent::below(container, capabilities, top.path(), &grants, &[]);
        Self { agent, _top: top }
    }
}

impl Deref for Placed {
    type Target = Agent;

    fn deref(&self) -> &Agent {
        &self.agent
    }
}

#[test]
fn asked_from_inside() {
    agent_windows::answer();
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
    let (before, said) = Placed::new("crazyagent.test.places.before", ours()).commits();
    assert!(!before, "{said}");
    let opened = Opened::new();
    let (after, said) = Placed::new("crazyagent.test.places.after", ours()).commits();
    assert!(after, "{said}");
    let (without, said) = Placed::new("crazyagent.test.places.without", Vec::new()).commits();
    assert!(!without, "{said}");
    drop(opened);
    let (closed, said) = Placed::new("crazyagent.test.places.closed", ours()).commits();
    assert!(!closed, "{said}");
}

/// A place's control bits and list, without the bit that only says Windows made the list by itself,
/// which any change of a list clears and which lets nobody in or out.
fn kept(place: &Place) -> (u16, Vec<u8>) {
    let (control, entries) = list(place.path());
    if control & SE_DACL_DEFAULTED != 0 {
        println!("BITS {control:#x}, made by Windows itself: {place:?}");
    }
    (control & !SE_DACL_DEFAULTED, entries)
}

/// Each place answers our box alone, and only for what the table names; the list of each differs
/// from the one before by our entry, a second run changes nothing, and closing gives the first
/// list back.
#[test]
#[ignore = "changes access lists of this computer and takes them back; needs an administrator"]
fn an_entry_for_our_capability_lets_no_other_container_in() {
    let _alone = alone();
    let ours = Placed::new("crazyagent.test.places.ours", vec![Capability::AgentPlaces]);
    let bare = Placed::new("crazyagent.test.places.bare", Vec::new());
    let other = Placed::new(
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
    let before: Vec<(u16, Vec<u8>)> = all.iter().map(kept).collect();
    assert_eq!(
        closed_to_agents([]).as_deref(),
        Some("the null device"),
        "the first closed place is named"
    );

    let opened = Opened::new();
    for (place, (control, first)) in all.iter().zip(&before) {
        let (now, second) = kept(place);
        assert_eq!(now, *control, "{place:?}");
        let wanted = place.kind().opened(first).unwrap().unwrap();
        assert!(same_entries(&second, &wanted), "{place:?}");
        assert!(place.is_open().unwrap());
        assert!(!place.open().unwrap(), "a second run changes nothing");
        assert_eq!(kept(place), (now, second));
    }
    assert_eq!(closed_to_agents([ours.project.as_path()]), None);
    assert_eq!(ours.asks(&wanted), vec![true; 4]);
    assert_eq!(ours.asks(&contents), vec![false; 2]);
    assert_eq!(bare.asks(&wanted), closed);
    assert_eq!(other.asks(&wanted), closed);

    drop(opened);
    for (place, (control, first)) in all.iter().zip(&before) {
        let (now, last) = kept(place);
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
        let agent = Placed::new(name, vec![Capability::AgentPlaces]);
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
