#![cfg(windows)]

mod agent_windows;

use agent_windows::{Agent, list, user_folder};
use crazyagent_win_sandbox::dacl::{ALL_APPLICATION_PACKAGES, entries, holds_allow};
use crazyagent_win_sandbox::grants::decode;
use crazyagent_win_sandbox::places::same_entries;
use crazyagent_win_sandbox::plan::Access;
use crazyagent_win_sandbox::private::{self, Store};
use crazyagent_win_sandbox::profile::{BoundaryProfile, Capability, Guard, Guarded};
use crazyagent_win_sandbox::request::REFUSED_EXIT;
use crazyagent_win_sandbox::wait::Wait;
use crazyagent_win_sandbox::ways::{WAY_RIGHTS, opened};
use crazyagent_win_sandbox::{access_lock, closed_to_agents, container_sid, elevated, release};
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};
use windows_sys::Wdk::Foundation::{NtQueryObject, ObjectBasicInformation};
use windows_sys::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, GetLastError};
use windows_sys::Win32::Security::{
    ImpersonateLoggedOnUser, LOGON32_LOGON_INTERACTIVE, LOGON32_PROVIDER_DEFAULT, LogonUserW,
    RevertToSelf,
};
use windows_sys::Win32::System::Threading::CreateMutexW;

const LIST_FOLDER: u32 = 0x0001;
const ADD_FILE: u32 = 0x0002;
const DELETE: u32 = 0x0001_0000;
const WRITE_DAC: u32 = 0x0004_0000;
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
const BACKUP: u32 = 0x0200_0000;
const DENIED: i32 = 5;
const HOLD_NAME: &str = "CRAZYAGENT_TEST_HOLD_NAME";
const HOLD_TURN: &str = "CRAZYAGENT_TEST_HOLD_TURN";
/// How long a row keeps the lock while a start waits for it.
const HELD: Duration = Duration::from_millis(1500);
/// By when a start that nothing holds up has long ended.
const ENDS: Duration = Duration::from_secs(120);
const TOOLS: usize = 20;
const DEEP: &str = r"one\two\three\four\five\six\seven";
const STARTS: usize = 15;

/// An agent that waits until the row ends it, and its helper.
struct Live {
    helper: Child,
}

impl Live {
    fn new(agent: &Agent) -> Self {
        let mut helper = agent
            .command(
                &system("cmd.exe"),
                &["/d", "/q", "/c", "echo in& set /p x=& exit 0"],
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(helper.stdout.as_mut().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "in", "the agent runs");
        Self { helper }
    }

    fn ends(mut self) {
        let mut input = self.helper.stdin.take().unwrap();
        input.write_all(b"go\r\n").unwrap();
        drop(input);
        assert!(self.helper.wait().unwrap().success());
    }

    /// Stops the helper as the host's Stop does, with no chance to clean up.
    fn dies(mut self) {
        self.helper.kill().unwrap();
        self.helper.wait().unwrap();
    }
}

/// A program of Windows. Input: its file name. Output: its path.
fn system(program: &str) -> String {
    format!(
        r"{}\System32\{program}",
        std::env::var("SystemRoot").unwrap()
    )
}

fn sid(agent: &Agent) -> Vec<u8> {
    let profile = BoundaryProfile::load(&agent.profile).unwrap();
    container_sid(&profile.container).unwrap()
}

fn exits(agent: &Agent) {
    let done = agent.runs(&system("cmd.exe"), &["/d", "/c", "exit 0"]);
    assert!(done.status.success(), "{done:?}");
}

fn icacls(path: &Path, args: &[&str]) {
    let done = Command::new(system("icacls.exe"))
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

fn read(path: &Path) -> (u16, Vec<u8>) {
    list(path.to_str().unwrap())
}

/// How many entries a folder's list has for an agent's container, each of which must be the way.
fn ways(path: &Path, agent: &Agent) -> usize {
    let (_, list) = read(path);
    let sid = sid(agent);
    let entries = entries(&list).unwrap();
    let ours = entries.iter().filter(|entry| entry.sid == sid);
    ours.inspect(|entry| {
        assert_eq!(
            (entry.allows, entry.flags, entry.mask),
            (true, 0, WAY_RIGHTS),
            "{path:?}"
        );
    })
    .count()
}

/// Asserts a folder's list and the way it inherits are what they were, whatever room is unused.
fn as_before(path: &Path, before: &(u16, Vec<u8>)) {
    let now = read(path);
    assert_eq!(now.0, before.0, "{path:?}");
    assert!(
        same_entries(&now.1, &before.1),
        "{path:?}: {now:?} {before:?}"
    );
}

/// Asserts the start of an agent stops at one folder and says why, and starts nothing.
fn stops_at(agent: &Agent, folder: &Path, why: &str) {
    let marker = agent.project.join("started.txt");
    let line = format!("echo started>{}", marker.display());
    let done = agent.runs(&system("cmd.exe"), &["/d", "/c", &line]);
    let said = String::from_utf8_lossy(&done.stderr);
    println!("{said}");
    assert_eq!(done.status.code(), Some(i32::from(REFUSED_EXIT)));
    let sentence = format!(
        "agent not started: the agent must pass through the folder {}, {why}",
        folder.display()
    );
    assert!(said.contains(&sentence), "{said}");
    assert!(!marker.exists());
}

#[test]
fn asked_from_inside() {
    agent_windows::answer();
}

/// The administrator step was done and this user has no such rights: git, which looks at every
/// folder above the project, makes a commit there, and the folders are closed again after it.
#[test]
#[ignore = "needs an ordinary user on a computer where the administrator step was done"]
fn git_makes_a_commit_two_folders_below_a_closed_one() {
    assert!(!elevated().unwrap(), "this row is about an ordinary user");
    let top = user_folder();
    let root = top.path().join("work").join("shop");
    let agent = Agent::below(
        "crazyagent.test.ways.git",
        vec![Capability::AgentPlaces],
        &root,
        &top.path().join("grants"),
        &[],
    );
    assert_eq!(closed_to_agents([agent.project.as_path()]), None);
    let above = [top.path(), root.parent().unwrap(), &root];
    let before = above.map(read);
    let (made, said) = agent.commits();
    assert!(made, "{said}");
    for (folder, before) in above.iter().zip(&before) {
        as_before(folder, before);
    }
}

/// Two agents side by side start at the same moment and end at the same moment, again and again,
/// first of one copy of the app and then of two copies that keep their data in different folders.
#[test]
fn two_starts_at_once_lose_no_entry() {
    for data in [["one", "one"], ["one", "two"]] {
        side_by_side(data);
    }
}

fn side_by_side(data: [&str; 2]) {
    let top = user_folder();
    let agents = [("left", data[0]), ("right", data[1])].map(|(name, data)| {
        let grants = top.path().join("data").join(data);
        let container = format!("crazyagent.test.ways.{name}");
        let root = top.path().join("work").join(name);
        Agent::below(
            &container,
            vec![Capability::AgentPlaces],
            &root,
            &grants,
            &[],
        )
    });
    let shared = [top.path().to_owned(), top.path().join("work")];
    let before = shared.each_ref().map(|folder| read(folder));
    for round in 0..8 {
        let at_once = Barrier::new(agents.len());
        let lives: Vec<Live> = std::thread::scope(|scope| {
            let starts = agents.each_ref().map(|agent| {
                scope.spawn(|| {
                    at_once.wait();
                    Live::new(agent)
                })
            });
            starts
                .into_iter()
                .map(|start| start.join().unwrap())
                .collect()
        });
        for folder in &shared {
            let found = agents.each_ref().map(|agent| ways(folder, agent));
            assert_eq!(found, [1, 1], "{data:?} round {round}: {folder:?}");
        }
        std::thread::scope(|scope| {
            for live in lives {
                scope.spawn(|| {
                    at_once.wait();
                    live.ends();
                });
            }
        });
        for (folder, before) in shared.iter().zip(&before) {
            as_before(folder, before);
        }
    }
}

/// While an agent runs, each folder above its own has one entry more, for its container and that
/// folder only, which shows it neither the names nor the contents; the user's own entries, their
/// order and inheritance stay, and at the end, and after a release, every list is the one before.
#[test]
fn a_release_leaves_the_list_as_it_was() {
    let top = user_folder();
    let middle = top.path().join("work");
    let beside = middle.join("beside");
    let note = middle.join("note.txt");
    fs::create_dir_all(&beside).unwrap();
    fs::write(&note, "note").unwrap();
    icacls(top.path(), &["/grant", "*S-1-1-0:(CI)(RX)"]);
    icacls(top.path(), &["/deny", "*S-1-5-32-546:(OI)(W)"]);
    icacls(&middle, &["/inheritance:d"]);
    let agent = Agent::below(
        "crazyagent.test.ways.release",
        vec![Capability::AgentPlaces],
        &middle.join("shop"),
        &top.path().join("grants"),
        &[],
    );
    let above = [top.path(), &middle, &agent.root];
    let others = [&beside, &note, &agent.project, &agent.home];
    let before = above.map(read);
    let others_before = others.map(|path| read(path));

    let live = Live::new(&agent);
    for (folder, (control, first)) in above.iter().zip(&before) {
        let now = read(folder);
        let wanted = opened(first, &sid(&agent)).unwrap().unwrap();
        assert_eq!(now.0, *control);
        assert!(same_entries(&now.1, &wanted), "{folder:?}");
    }
    for (path, before) in others[..2].iter().zip(&others_before) {
        as_before(path, before);
    }
    live.ends();
    for (folder, before) in above.iter().zip(&before) {
        as_before(folder, before);
    }

    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let asked = [
        (WAY_RIGHTS, text(&middle)),
        (WAY_RIGHTS | LIST_FOLDER, text(&middle)),
        (WAY_RIGHTS, text(&beside)),
        (WAY_RIGHTS, text(&note)),
    ];
    assert_eq!(agent.asks(&asked), [true, false, false, false]);

    release(&agent.profile, "crazyagent.test.ways.release").unwrap();
    for (path, before) in above.iter().zip(&before) {
        as_before(path, before);
    }
    for (path, (_, first)) in others.iter().zip(&others_before) {
        assert!(same_entries(&read(path).1, first), "{path:?}");
    }
}

/// A folder of Windows stays as it is, also for an administrator; the start names it and takes
/// back what it had opened by then.
#[test]
fn a_folder_of_windows_stops_the_start_and_is_named() {
    let data = PathBuf::from(std::env::var_os("ProgramData").unwrap());
    let shelf = tempfile::tempdir_in(&data).unwrap();
    let tool = shelf.path().join("tool");
    fs::create_dir(&tool).unwrap();
    let top = user_folder();
    let grants = top.path().join("grants");
    let agent = Agent::below(
        "crazyagent.test.ways.data",
        vec![Capability::AgentPlaces],
        &top.path().join("shop"),
        &grants,
        &[tool],
    );
    let before = [&data, top.path()].map(read);
    let why = "which belongs to Windows or an administrator, not to you";
    stops_at(&agent, &data, why);
    as_before(&data, &before[0]);
    as_before(top.path(), &before[1]);
}

/// What Windows answers when this user opens an object. Inputs: the object and the rights. Output:
/// the open object, or the error's number.
fn opens(path: &Path, rights: u32) -> Result<File, i32> {
    OpenOptions::new()
        .access_mode(rights)
        .custom_flags(BACKUP)
        .open(path)
        .map_err(|error| error.raw_os_error().unwrap())
}

/// Prints who this user is, a folder's list as Windows says it and every right he gets on it.
fn told(folder: &Path) {
    let who = Command::new(system("whoami.exe")).arg("/all").output();
    println!("{}", String::from_utf8_lossy(&who.unwrap().stdout));
    listed("before", folder);
    let most = opens(folder, MAXIMUM_ALLOWED).unwrap();
    let mut basic = [0_u32; 14];
    // SAFETY: the object is open and the buffer is writable for the size passed.
    let status = unsafe {
        NtQueryObject(
            most.as_raw_handle(),
            ObjectBasicInformation,
            basic.as_mut_ptr().cast(),
            size_of_val(&basic) as u32,
            std::ptr::null_mut(),
        )
    };
    println!(
        "most rights: status {status:#x}, granted {:#010x}",
        basic[1]
    );
}

fn listed(when: &str, folder: &Path) {
    let shown = Command::new(system("icacls.exe")).arg(folder).output();
    println!(
        "{when}: {}",
        String::from_utf8_lossy(&shown.unwrap().stdout)
    );
}

/// A folder another account made, where this user may work but not change the list, stays as it is,
/// and the start names it.
#[test]
#[ignore = "needs an ordinary user and a folder that another account made for him"]
fn a_folder_this_user_may_not_change_stops_the_start_and_is_named() {
    assert!(!elevated().unwrap(), "this row is about an ordinary user");
    let closed = PathBuf::from(std::env::var_os("CRAZYAGENT_TEST_ANOTHERS_FOLDER").unwrap());
    told(&closed);
    assert_eq!(opens(&closed, WRITE_DAC).err(), Some(DENIED));
    let top = user_folder();
    let agent = Agent::below(
        "crazyagent.test.ways.closed",
        vec![Capability::AgentPlaces],
        &closed.join("shop"),
        &top.path().join("grants"),
        &[],
    );
    let before = [&closed, &agent.root].map(|folder| read(folder));
    let why = "which your account may not change (Windows error 5)";
    stops_at(&agent, &closed, why);
    as_before(&closed, &before[0]);
    as_before(&agent.root, &before[1]);
}

/// A folder whose list has an entry for whoever owns it is opened exactly when Windows lets this
/// user change it: then the agent passes it while it runs, else the start stops there.
#[test]
fn a_folder_is_opened_only_when_windows_lets_this_user_change_it() {
    let top = user_folder();
    let owned = top.path().join("owned");
    let agent = Agent::below(
        "crazyagent.test.ways.owned",
        vec![Capability::AgentPlaces],
        &owned.join("shop"),
        &top.path().join("grants"),
        &[],
    );
    icacls(
        &owned,
        &[
            "/inheritance:r",
            "/grant",
            "*S-1-1-0:(OI)(CI)(M)",
            "*S-1-3-4:(M)",
            "*S-1-5-32-546:(WDAC)",
        ],
    );
    told(&owned);
    let before = read(&owned);
    let may = opens(&owned, WRITE_DAC).map(drop);
    println!("this user may change the list: {may:?}");
    match may {
        Ok(()) => {
            let live = Live::new(&agent);
            listed("while the agent runs", &owned);
            assert_eq!(ways(&owned, &agent), 1);
            live.ends();
        }
        Err(code) => {
            assert_eq!(code, DENIED);
            let why = "which your account may not change (Windows error 5)";
            stops_at(&agent, &owned, why);
        }
    }
    listed("after", &owned);
    as_before(&owned, &before);
}

/// A box the app starts for the owner's own git is no agent's, so no folder is opened to it.
#[test]
fn a_box_that_is_no_agents_opens_no_folder() {
    let top = user_folder();
    let before = read(top.path());
    let owners = Agent::below(
        "crazyagent.test.ways.owners",
        vec![Capability::InternetClient],
        &top.path().join("shop"),
        &top.path().join("grants"),
        &[],
    );
    let live = Live::new(&owners);
    assert_eq!(read(top.path()), before);
    live.ends();
    assert_eq!(read(top.path()), before);
}

/// A folder every container passes already, such as one of an installed program, stays as it is,
/// and nothing is left to take back. Run by an ordinary user, the row also shows that the helper
/// needs no right on the folder that this user lacks.
#[test]
fn a_program_folder_every_container_passes_is_left_alone() {
    let program = PathBuf::from(std::env::var_os("ProgramFiles").unwrap()).join("Git");
    let before = read(&program);
    let every = &ALL_APPLICATION_PACKAGES;
    assert!(holds_allow(&before.1, every, WAY_RIGHTS));
    let top = user_folder();
    let grants = top.path().join("grants");
    let agent = Agent::below(
        "crazyagent.test.ways.program",
        vec![Capability::AgentPlaces],
        &top.path().join("shop"),
        &grants,
        &[program.join("cmd")],
    );
    for _ in 0..2 {
        let done = agent.runs(&system("cmd.exe"), &["/d", "/c", "exit 0"]);
        assert!(done.status.success() && done.stderr.is_empty(), "{done:?}");
    }
    assert_eq!(read(&program), before);
    let record = fs::read_to_string(grants.join("container-crazyagent.test.ways.program.grants"));
    let left = decode(&record.unwrap()).unwrap();
    assert!(
        left.entries
            .iter()
            .all(|entry| entry.access != Access::Pass)
    );
}

/// A junction in the place of a folder on the way is named, and what it leads to is not changed.
#[test]
fn a_junction_on_the_way_stops_the_start_and_is_not_followed() {
    let top = user_folder();
    let real = top.path().join("real");
    let link = top.path().join("link");
    fs::create_dir_all(real.join("inner")).unwrap();
    let made = Command::new(system("cmd.exe"))
        .args(["/d", "/c", "mklink", "/J"])
        .args([&link, &real])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let before = [real.clone(), real.join("inner")].map(|path| read(&path));
    let agent = Agent::below(
        "crazyagent.test.ways.link",
        vec![Capability::AgentPlaces],
        &link.join("inner").join("shop"),
        &top.path().join("grants"),
        &[],
    );
    stops_at(&agent, &link, "which is a link or junction");
    as_before(&real, &before[0]);
    as_before(&real.join("inner"), &before[1]);
    assert_eq!(ways(top.path(), &agent), 0);
}

/// A folder opened in a hidden path is read and never changed by the agent, which gets nothing of
/// the hidden path's names, the folder beside it or what a junction there leads to. A profile that
/// names more of the hidden path, or opens the junction, starts nothing.
#[test]
fn a_folder_opened_in_a_hidden_path_is_read_and_nothing_beside_it_is() {
    let top = user_folder();
    let hidden = top.path().join("hidden");
    let [own, beside, link] = ["own", "beside", "link"].map(|name| hidden.join(name));
    for folder in [&own, &beside] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("note.txt"), "a hook").unwrap();
    }
    let made = Command::new(system("cmd.exe"))
        .args(["/d", "/c", "mklink", "/J"])
        .args([&link, &beside])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let agent = Agent::below(
        "crazyagent.test.ways.opened",
        vec![Capability::AgentPlaces],
        &top.path().join("shop"),
        &top.path().join("grants"),
        std::slice::from_ref(&own),
    );
    let before = [&hidden, &beside].map(|path| read(path));
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let mut profile = BoundaryProfile::load(&agent.profile).unwrap();
    profile.opened = vec![text(&own)];
    profile.guarded.push(Guarded {
        path: text(&hidden),
        guard: Guard::Hidden,
    });
    let set = |profile: &BoundaryProfile| {
        fs::write(&agent.profile, profile.encode().unwrap()).unwrap();
    };

    set(&profile);
    let note = |folder: &Path| text(&folder.join("note.txt"));
    let given = agent.asks(&[
        (LIST_FOLDER, text(&own)),
        (LIST_FOLDER, note(&own)),
        (ADD_FILE, text(&own)),
        (ADD_FILE, note(&own)),
        (DELETE, note(&own)),
        (WRITE_DAC, text(&own)),
        (LIST_FOLDER, text(&hidden)),
        (ADD_FILE, text(&hidden)),
        (LIST_FOLDER, text(&beside)),
        (LIST_FOLDER, note(&beside)),
        (ADD_FILE, note(&beside)),
        (LIST_FOLDER, note(&link)),
    ]);
    let (reads, rest) = given.split_at(2);
    assert_eq!(reads, [true, true]);
    assert_eq!(rest, [false; 10]);
    as_before(&hidden, &before[0]);
    as_before(&beside, &before[1]);

    let refuses = |wider: &BoundaryProfile, why: &str| {
        set(wider);
        let done = agent.runs(&system("cmd.exe"), &["/d", "/c", "exit 0"]);
        let code = Some(i32::from(REFUSED_EXIT));
        assert_eq!(done.status.code(), code, "{done:?}");
        assert!(
            String::from_utf8_lossy(&done.stderr).contains(why),
            "{done:?}"
        );
    };
    for more in [&beside, &hidden] {
        let mut wider = profile.clone();
        wider.read_roots.push(text(more));
        refuses(&wider, "a read root sits in a hidden path");
    }
    for more in [&own, &beside] {
        let mut wider = profile.clone();
        wider.write_roots.push(text(more));
        refuses(&wider, "a writable root sits in a protected path");
    }
    let mut linked = profile.clone();
    linked.read_roots = vec![text(&link)];
    linked.opened = vec![text(&link)];
    refuses(&linked, "an opened folder is missing or behind a link");
    as_before(&hidden, &before[0]);
    as_before(&beside, &before[1]);
}

/// A helper that is killed leaves its entries. The next start of any agent takes them back, but
/// not those of an agent that runs, and an agent run twice keeps them until the second run ends.
#[test]
fn a_killed_helpers_entries_go_at_the_next_start_and_a_running_agents_stay() {
    let top = user_folder();
    let before = read(top.path());
    let grants = top.path().join("grants");
    let [killed, running, next] = ["killed", "running", "next"].map(|name| {
        let container = format!("crazyagent.test.ways.{name}");
        Agent::below(
            &container,
            vec![Capability::AgentPlaces],
            &top.path().join(name),
            &grants,
            &[],
        )
    });
    let counts = || [&killed, &running, &next].map(|agent| ways(top.path(), agent));

    let live = Live::new(&running);
    Live::new(&killed).dies();
    assert_eq!(counts(), [1, 1, 0]);
    exits(&next);
    assert_eq!(counts(), [0, 1, 0], "another agent's start takes them back");

    Live::new(&killed).dies();
    assert_eq!(counts(), [1, 1, 0]);
    exits(&killed);
    assert_eq!(counts(), [0, 1, 0], "and so does the agent's own");

    let second = Live::new(&running);
    live.ends();
    assert_eq!(counts(), [0, 1, 0], "the second run still needs them");
    second.ends();
    as_before(top.path(), &before);

    Live::new(&killed).dies();
    release(&killed.profile, "crazyagent.test.ways.killed").unwrap();
    as_before(top.path(), &before);
}

/// The same agent runs twice, the second time with another tool: each run passes to its own tool
/// until both have ended, whichever ends first.
#[test]
fn two_runs_of_one_agent_keep_each_others_ways() {
    for first_ends_first in [true, false] {
        let top = user_folder();
        let [left, right] = ["left", "right"].map(|tool| top.path().join("tools").join(tool));
        for tool in [&left, &right] {
            fs::create_dir_all(tool.join("bin")).unwrap();
        }
        let with = |tool: &Path| {
            Agent::below(
                "crazyagent.test.ways.twice",
                vec![Capability::AgentPlaces],
                &top.path().join("shop"),
                &top.path().join("grants"),
                &[tool.join("bin")],
            )
        };
        let agent = with(&left);
        let above = [top.path(), &left, &right];
        let before = above.map(read);
        let counts = || above.map(|folder| ways(folder, &agent));

        let first = Live::new(&agent);
        assert_eq!(counts(), [1, 1, 0]);
        let second = Live::new(&with(&right));
        assert_eq!(counts(), [1, 1, 1], "the second start closes nothing");
        let (one, other) = if first_ends_first {
            (first, second)
        } else {
            (second, first)
        };
        one.ends();
        assert_eq!(counts(), [1, 1, 1], "{first_ends_first}");
        other.ends();
        for (folder, before) in above.iter().zip(&before) {
            as_before(folder, before);
        }
    }
}

/// The app keeps agents' folders inside its own private one, which it opens again and again.
#[test]
fn a_private_folder_an_agent_passes_through_still_opens_as_private() {
    let top = user_folder();
    let state = top.path().join("state");
    drop(private::dir(&state).unwrap());
    let agent = Agent::below(
        "crazyagent.test.ways.private",
        vec![Capability::AgentPlaces],
        &state.join("agents").join("a1"),
        &state.join("boundary-grants"),
        &[],
    );
    let live = Live::new(&agent);
    assert_eq!(ways(&state, &agent), 1);
    drop(private::dir(&state).unwrap());
    drop(private::open_dir(&state).unwrap());
    drop(private::store_dir(&state, Store::Database).unwrap());
    live.ends();
    assert_eq!(ways(&state, &agent), 0);
    drop(private::dir(&state).unwrap());
}

/// The name of the lock that builds before this one shared, which any program could make first.
fn old_name() -> String {
    let user = private::user_sid().unwrap();
    let user: String = user.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(r"Global\crazyagent-access-lists-{user}")
}

/// Makes a lock of the whole computer by name and takes it. Input: the name. Output: the held
/// lock, or the error's number.
fn hold(name: &str) -> Result<OwnedHandle, u32> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: the name ends in a zero and outlives the call.
    let made = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
    // SAFETY: the call takes nothing.
    let code = unsafe { GetLastError() };
    if made.is_null() || code != 0 {
        return Err(code);
    }
    // SAFETY: the handle was just opened and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(made) })
}

/// The program [`an_agent_can_open_nothing_of_the_lock`] starts in the box; without its variable
/// it does nothing.
#[test]
fn named_from_inside() {
    let Ok(name) = std::env::var(HOLD_NAME) else {
        return;
    };
    let held = hold(&name);
    println!("\nNAME from inside a box: {held:?}");
}

/// The program [`a_start_goes_on_when_the_helper_before_it_is_killed`] ends; without its variable it
/// does nothing. It takes the lock and keeps it until its input ends.
#[test]
fn turn_held_until_killed() {
    if std::env::var_os(HOLD_TURN).is_none() {
        return;
    }
    let file = private::file(&access_lock().unwrap(), false).unwrap();
    let wait = Wait::lasting(ENDS);
    let taken = wait.answer(|| Ok::<_, ()>(private::lock(&file).ok()));
    assert_eq!(taken, Ok(Some(())));
    println!("\nheld");
    let _ = std::io::stdin().read_line(&mut String::new());
}

/// Starts an agent that ends at once. Output: where its result comes when it has ended.
fn starts(agent: &Agent) -> Receiver<Output> {
    let mut command = agent.command(&system("cmd.exe"), &["/d", "/c", "exit 0"]);
    let (ended, ends) = channel();
    std::thread::spawn(move || ended.send(command.output().unwrap()));
    ends
}

/// A program that made and holds the lock's former name keeps no agent from starting.
#[test]
fn a_start_waits_for_no_name_another_program_can_hold() {
    let _held = hold(&old_name()).unwrap();
    let top = user_folder();
    let agent = Agent::below(
        "crazyagent.test.ways.name",
        vec![Capability::AgentPlaces],
        &top.path().join("shop"),
        &top.path().join("grants"),
        &[],
    );
    let done = starts(&agent).recv_timeout(ENDS).expect("the start waits");
    assert!(done.status.success(), "{done:?}");
}

/// A start waits for the helper that has the turn and goes on when that one is killed. The two have
/// different variables and grants folders, so they agree on the lock without them.
#[test]
#[ignore = "holds the lock that every start of this user waits for"]
fn a_start_goes_on_when_the_helper_before_it_is_killed() {
    let top = user_folder();
    let agent = Agent::below(
        "crazyagent.test.ways.waits",
        vec![Capability::AgentPlaces],
        &top.path().join("shop"),
        &top.path().join("grants"),
        &[],
    );
    exits(&agent);
    let mut holder = Command::new(std::env::current_exe().unwrap())
        .args(["turn_held_until_killed", "--exact", "--nocapture"])
        .env(HOLD_TURN, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(holder.stdout.take().unwrap()).lines();
    assert!(said.any(|line| line.unwrap().trim() == "held"));
    let start = starts(&agent);
    let early = start.recv_timeout(HELD);
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert_eq!(early.err(), Some(RecvTimeoutError::Timeout));
    let done = start.recv_timeout(ENDS).expect("the start still waits");
    assert!(done.status.success(), "{done:?}");
}

/// The two lock files and their folder, each with every right that could hold, change or move it.
fn asked_of_the_lock() -> Vec<(u32, PathBuf)> {
    let file = access_lock().unwrap();
    let folder = file.parent().unwrap().to_owned();
    let both = [WAY_RIGHTS, GENERIC_READ, GENERIC_WRITE, WRITE_DAC, DELETE];
    let of = |path: &PathBuf| both.map(|rights| (rights, path.clone()));
    let mut all = of(&file).to_vec();
    all.extend(of(&file.with_file_name("one-file-each.lock")));
    all.extend(of(&folder));
    all.extend([(LIST_FOLDER, folder.clone()), (ADD_FILE, folder)]);
    all
}

/// Neither the lock nor its folder opens from inside a box for any right, while this user's own
/// programs open both. It also prints whether a box could make the lock's former name.
#[test]
fn an_agent_can_open_nothing_of_the_lock() {
    let top = user_folder();
    let agent = Agent::below(
        "crazyagent.test.ways.inside",
        vec![Capability::AgentPlaces],
        &top.path().join("shop"),
        &top.path().join("grants"),
        &[],
    );
    exits(&agent);
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let asked = asked_of_the_lock();
    let mut wanted = vec![(LIST_FOLDER, text(&agent.home))];
    wanted.extend(asked.iter().map(|(rights, path)| (*rights, text(path))));
    let answers = agent.asks(&wanted);
    assert!(answers[0], "the box opens its own folder");
    assert_eq!(answers[1..], vec![false; asked.len()]);
    for path in [&asked[0].1, &asked[asked.len() - 1].1] {
        opens(path, GENERIC_READ).unwrap();
    }

    let program = agent.home.join("ask.exe");
    let named = agent
        .command(
            program.to_str().unwrap(),
            &["named_from_inside", "--exact", "--nocapture"],
        )
        .env(HOLD_NAME, old_name())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&named.stdout);
    println!("{said}");
    assert!(said.contains("NAME from inside a box: "), "{named:?}");
}

/// An ordinary account of this computer that lives as long as the row, and its logon.
struct Stranger {
    logon: Option<OwnedHandle>,
}

impl Stranger {
    const NAME: &str = "crazyagent-row";

    fn net(args: &[&str]) -> Output {
        let program = system("net.exe");
        Command::new(program)
            .arg("user")
            .args(args)
            .output()
            .unwrap()
    }

    fn new() -> Self {
        let word = RandomState::new().build_hasher().finish();
        let word = format!("aA1!{word:016x}")[..14].to_owned();
        let made = Self::net(&[Self::NAME, &word, "/add"]);
        assert!(made.status.success(), "{made:?}");
        let mut stranger = Self { logon: None };
        let [name, here, word] =
            [Self::NAME, ".", &word].map(|text| text.encode_utf16().chain([0]).collect::<Vec<_>>());
        let mut logon = std::ptr::null_mut();
        // SAFETY: the three texts end in a zero, and they and `logon` outlive the call.
        let on = unsafe {
            LogonUserW(
                name.as_ptr(),
                here.as_ptr(),
                word.as_ptr(),
                LOGON32_LOGON_INTERACTIVE,
                LOGON32_PROVIDER_DEFAULT,
                &mut logon,
            )
        };
        assert_ne!(on, 0, "{}", std::io::Error::last_os_error());
        // SAFETY: the call above gave this handle, and nothing else owns it.
        stranger.logon = Some(unsafe { OwnedHandle::from_raw_handle(logon) });
        stranger
    }

    /// Does something on this thread as the account. Input: what. Output: its result.
    fn does<T>(&self, what: impl FnOnce() -> T) -> T {
        let logon = self.logon.as_ref().unwrap();
        // SAFETY: the logon is open.
        let on = unsafe { ImpersonateLoggedOnUser(logon.as_raw_handle()) };
        assert_ne!(on, 0, "{}", std::io::Error::last_os_error());
        let done = what();
        // SAFETY: the call takes nothing.
        assert_ne!(unsafe { RevertToSelf() }, 0);
        done
    }
}

impl Drop for Stranger {
    fn drop(&mut self) {
        self.logon = None;
        let gone = Self::net(&[Self::NAME, "/delete"]);
        println!("{gone:?}");
    }
}

/// Another ordinary account of this computer opens neither the lock nor its folder. It also prints
/// whether that account could make the lock's former name.
#[test]
#[ignore = "makes an account for as long as it runs; needs an administrator"]
fn another_account_can_open_nothing_of_the_lock() {
    assert!(elevated().unwrap(), "this row makes an account");
    let top = user_folder();
    let agent = Agent::below(
        "crazyagent.test.ways.stranger",
        vec![Capability::AgentPlaces],
        &top.path().join("shop"),
        &top.path().join("grants"),
        &[],
    );
    exits(&agent);
    let asked = asked_of_the_lock();
    let open = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("win.ini");
    let name = old_name();
    let stranger = Stranger::new();
    let (control, answers, named) = stranger.does(|| {
        let control = opens(&open, GENERIC_READ).err();
        let answers: Vec<Option<i32>> = asked
            .iter()
            .map(|(rights, path)| opens(path, *rights).err())
            .collect();
        (control, answers, hold(&name).map(drop))
    });
    println!("NAME by another account: {named:?}");
    assert_eq!(control, None, "the account opens what everybody may");
    assert_eq!(answers, vec![Some(DENIED); asked.len()]);
}

/// How long a start and end take in milliseconds: the middle one and the longest.
fn cost(agent: &Agent) -> (u128, u128) {
    let (middle, longest) = times(|| exits(agent));
    (middle.as_millis(), longest.as_millis())
}

fn times(what: impl Fn()) -> (Duration, Duration) {
    let mut taken: Vec<Duration> = (0..STARTS)
        .map(|_| {
            let begun = Instant::now();
            what();
            begun.elapsed()
        })
        .collect();
    taken.sort();
    (taken[STARTS / 2], taken[STARTS - 1])
}

/// Prints what single parts of a start take, to compare with the whole. Inputs: when, a folder to
/// write in, the folders on the way and an agent without any.
fn parts(when: &str, work: &Path, above: &[PathBuf], plain: &Agent) {
    let flush = || {
        let new = work.join("part.new");
        let mut file = File::create(&new).unwrap();
        file.write_all(&[b'x'; 4096]).unwrap();
        file.sync_all().unwrap();
        drop(file);
        fs::rename(&new, work.join("part")).unwrap();
    };
    let program = || {
        let done = Command::new(system("cmd.exe"))
            .args(["/d", "/c", "exit 0"])
            .status();
        assert!(done.unwrap().success());
    };
    let lists = || above.iter().for_each(|folder| drop(read(folder)));
    let print = |what: &str, (middle, longest): (Duration, Duration)| {
        println!("PART {when}: {what}: middle {middle:?}, longest {longest:?}");
    };
    print("a program with no box", times(program));
    print("a box with no folder on the way", times(|| exits(plain)));
    print("one record written and flushed", times(flush));
    print("every list read once", times(lists));
}

/// Prints what the ways cost: a project eight folders deep with twenty read folders, against the
/// same folders when every container passes them already, on a quiet computer and with every
/// processor busy.
#[test]
#[ignore = "a measurement, run alone"]
fn the_cost_of_the_ways_of_a_start_is_measured() {
    let made = ["closed", "open"].map(|name| {
        let top = user_folder();
        let tools: Vec<PathBuf> = (0..TOOLS)
            .map(|tool| {
                top.path()
                    .join("tools")
                    .join(format!("t{tool}"))
                    .join("bin")
            })
            .collect();
        for tool in &tools {
            fs::create_dir_all(tool).unwrap();
        }
        let agent = Agent::below(
            &format!("crazyagent.test.ways.cost.{name}"),
            vec![Capability::AgentPlaces],
            &top.path().join(DEEP),
            &top.path().join("grants"),
            &tools,
        );
        let mut above: Vec<PathBuf> = tools
            .iter()
            .map(|tool| tool.parent().unwrap().to_owned())
            .collect();
        above.push(top.path().join("tools"));
        let deep = agent.root.ancestors();
        above.extend(
            deep.take_while(|path| path.starts_with(top.path()))
                .map(Path::to_owned),
        );
        if name == "open" {
            for folder in &above {
                icacls(folder, &["/grant", "*S-1-15-2-1:(RX)"]);
                assert!(holds_allow(
                    &read(folder).1,
                    &ALL_APPLICATION_PACKAGES,
                    WAY_RIGHTS
                ));
            }
        }
        exits(&agent);
        (top, agent, above)
    });
    let [closed, open] = &made;
    let live = Live::new(&closed.1);
    assert!(closed.2.iter().all(|folder| ways(folder, &closed.1) == 1));
    live.ends();
    let owners = Agent::below(
        "crazyagent.test.ways.cost.plain",
        vec![Capability::InternetClient],
        &closed.0.path().join("plain"),
        &closed.0.path().join("grants"),
        &[],
    );
    let print = |when: &str| {
        for (what, agent) in [("opened", &closed.1), ("open already", &open.1)] {
            let (middle, longest) = cost(agent);
            println!(
                "WAYS {when}: {} folders {what}: middle {middle} ms, longest {longest} ms",
                closed.2.len()
            );
        }
        parts(when, closed.0.path(), &closed.2, &owners);
    };
    println!();
    print("quiet");
    let busy = AtomicBool::new(true);
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().unwrap().get() {
            scope.spawn(|| {
                while busy.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        print("every processor busy");
        busy.store(false, Ordering::Relaxed);
    });
}
