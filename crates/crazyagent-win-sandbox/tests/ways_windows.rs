#![cfg(windows)]

mod agent_windows;

use agent_windows::{Agent, list, user_folder};
use crazyagent_win_sandbox::dacl::{ALL_APPLICATION_PACKAGES, entries, holds_allow};
use crazyagent_win_sandbox::grants::decode;
use crazyagent_win_sandbox::places::same_entries;
use crazyagent_win_sandbox::plan::Access;
use crazyagent_win_sandbox::private::{self, Store};
use crazyagent_win_sandbox::profile::{BoundaryProfile, Capability};
use crazyagent_win_sandbox::request::REFUSED_EXIT;
use crazyagent_win_sandbox::ways::{WAY_RIGHTS, opened};
use crazyagent_win_sandbox::{closed_to_agents, container_sid, elevated, release};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Barrier;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const LIST_FOLDER: u32 = 1;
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

/// Two agents side by side start at the same moment and end at the same moment, again and again.
#[test]
fn two_starts_at_once_lose_no_entry() {
    let top = user_folder();
    let grants = top.path().join("grants");
    let agents = ["left", "right"].map(|name| {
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
            assert_eq!(found, [1, 1], "round {round}: {folder:?}");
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

/// A folder whose list keeps even its owner from changing it stays as it is, and the start names
/// it. An administrator who may restore files changes any list, so this row needs a user without
/// that right.
#[test]
#[ignore = "needs an ordinary user, whom Windows holds to the folder's list"]
fn a_folder_this_user_may_not_change_stops_the_start_and_is_named() {
    assert!(!elevated().unwrap(), "this row is about an ordinary user");
    let top = user_folder();
    let grants = top.path().join("grants");
    let closed = top.path().join("closed");
    let agent = Agent::below(
        "crazyagent.test.ways.closed",
        vec![Capability::AgentPlaces],
        &closed.join("shop"),
        &grants,
        &[],
    );
    icacls(
        &closed,
        &[
            "/inheritance:r",
            "/grant",
            "*S-1-1-0:(OI)(CI)(M)",
            "*S-1-3-4:(M)",
            "*S-1-5-32-546:(WDAC)",
        ],
    );
    let before = read(&closed);
    let why = "which your account may not change (Windows error 5)";
    stops_at(&agent, &closed, why);
    as_before(&closed, &before);
    assert_eq!(ways(top.path(), &agent), 0);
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
    assert!(left.iter().all(|entry| entry.access != Access::Pass));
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

/// How long a start and end take in milliseconds: the middle one and the longest.
fn cost(agent: &Agent) -> (u128, u128) {
    let mut taken: Vec<Duration> = (0..STARTS)
        .map(|_| {
            let begun = Instant::now();
            exits(agent);
            begun.elapsed()
        })
        .collect();
    taken.sort();
    (taken[STARTS / 2].as_millis(), taken[STARTS - 1].as_millis())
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
    let print = |when: &str| {
        for (what, agent) in [("opened", &closed.1), ("open already", &open.1)] {
            let (middle, longest) = cost(agent);
            println!(
                "WAYS {when}: {} folders {what}: middle {middle} ms, longest {longest} ms",
                closed.2.len()
            );
        }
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
