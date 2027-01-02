//! What a program started in a terminal of a project's editor does after the terminal's end.

use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kernel_processes::exec::Runs;
use kernel_processes::finding::Places;
use kernel_processes::spawn_gate;
use serde_json::{Value, json};

use crate::agents::AgentCaps;
use crate::agents::host::HostProjects;
use crate::agents::tests::unconfirmed::unconfirming;
use crate::agents::tests::{Counted, PLUGIN, git, layout_of};
use crate::daemon::dispatch::{Dispatch, Phase, Picking};
use crate::editor::bridge::Bridge;
use crate::editor::bridge::tests::{ask, session};
use crate::editor::serve::tests::{install, unconfirm};
use crate::gateway::bundled_grants;
use crate::layout::{LayoutScope, host_finding_seed};
use crate::poll_support::poll_until;
use crate::project_policy::FULL_ACCESS_WARNING;
use crate::projects_served_tests::owner_confirmed;
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;
use sdk::generated::agents::Provide;

const WAIT: Duration = Duration::from_secs(60);
const PLACE: &str = "CRAZYAGENT_TEST_EDITOR_TERMINAL";

/// Starts a program that leaves the terminal's process group and writes until a minute is over: into
/// a file of the folder it is given and one of another folder, each by its full path. Inputs: the
/// way it leaves, the folder and the other one. `setsid` stays a child of this command, `double`
/// has lost its parent, and `again` is a pair of which each starts the other again.
const ESCAPE: &str = r#"use POSIX ();
use Time::HiRes qw(time sleep);
my ($way, $top, $other) = @ARGV;
my $until = time + 60;
open(my $pids, '>>', "$top/$way.pids") or die;
sub note { syswrite($pids, "$$\n") }
sub beat {
    for my $at ($top, $other) { if (open(my $f, '>', "$at/$way.beat")) { syswrite($f, time); close $f } }
    sleep 0.02;
}
sub leave { POSIX::setsid() > 0 or POSIX::_exit(1); open(STDIN, '<', '/dev/null'); open(STDOUT, '>', '/dev/null'); open(STDERR, '>', '/dev/null'); note() }
sub again {
    for my $turn (0..400) {
        pipe(my $wait, my $held) or POSIX::_exit(1);
        my $next = fork() // POSIX::_exit(1);
        if ($next) { close $wait; beat() while time < $until; POSIX::_exit(0) }
        close $held; note(); sysread($wait, my $gone, 1);
        POSIX::_exit(0) if time >= $until;
    }
    POSIX::_exit(0);
}
my $first = fork() // die;
if ($first) { waitpid($first, 0) if $way ne 'setsid'; sleep 0.01 until -s "$top/$way.beat"; print "le", "ft\n"; waitpid($first, 0); exit 0 }
leave();
if ($way ne 'setsid') { POSIX::_exit(0) if fork(); note() }
again() if $way eq 'again';
beat() while time < $until;
"#;

const WAYS: [&str; 3] = ["setsid", "double", "again"];

/// A stand-in editor that starts the program of [`ESCAPE`] named in its data folder's `task`, as a task
/// of the editor does, and then listens on its `--port`.
const EDITOR: &str = r#"#!/usr/bin/perl
use IO::Socket::INET;
my %a; $a{$ARGV[$_]} = $ARGV[$_+1] for 0..$#ARGV-1;
alarm 60;
open(my $task, '<', 'task') or die; chomp(my @task = <$task>);
if (!fork()) { exec '/usr/bin/perl', @task }
my $s = IO::Socket::INET->new(LocalAddr=>'127.0.0.1', LocalPort=>$a{'--port'}, Listen=>8) or die;
1 while $s->accept;
"#;

/// A project in a place that outlives the host serving it, kept outside the projects folder or
/// inside it.
struct Place {
    base: PathBuf,
    env: Vec<(&'static str, OsString)>,
    root: PathBuf,
}

/// A host over a place, with the bridge its project's running editor holds.
struct Host {
    dispatch: Dispatch,
    caps: Arc<AgentCaps>,
    project: String,
    _scope: LayoutScope,
}

impl Place {
    fn at(base: &Path, root: &str) -> Self {
        let base = base.canonicalize().expect("a real folder");
        let env = vec![
            ("HOME", base.join("home").into_os_string()),
            ("LOCALAPPDATA", base.join("data").into_os_string()),
        ];
        let root = base.join(root);
        Self { base, env, root }
    }

    fn other(&self) -> PathBuf {
        self.base.join("other")
    }

    fn host(&self) -> Host {
        self.host_ending(None)
    }

    /// A host whose confined terminals end as another spawn has it. Input: it, none for the
    /// host's own.
    fn host_ending(&self, spawn: Option<kernel_processes::exec::Spawn>) -> Host {
        for made in ["home", "data", "projects", "next", "other"] {
            fs::create_dir_all(self.base.join(made)).expect("a folder");
        }
        fs::create_dir_all(&self.root).expect("the project");
        let layout = layout_of(&self.env);
        layout.prepare().expect("prepared");
        let scope = LayoutScope::enter(&layout);
        let state = layout.state_root().to_path_buf();
        let mut writer = store::open(&state).expect("the store");
        if kernel_storage::fs_home::home::home(&writer)
            .expect("read")
            .is_none()
        {
            git(&self.root, &["init", "-q", "-b", "main"]);
            let tx = writer.transaction().expect("a write");
            kernel_storage::fs_home::home::set_home(&tx, &self.base.join("projects"))
                .expect("a home");
            tx.commit().expect("committed");
        }
        let caps = AgentCaps::new(
            layout.clone(),
            Places::new(
                vec!["/usr/bin".into(), "/bin".into()],
                None,
                host_finding_seed(&layout),
            ),
            Box::new(HostProjects(state.clone())),
            Box::new(Counted::default()),
        );
        let mut caps = caps.expect("the provider");
        if let Some(spawn) = spawn {
            caps.runs = Arc::new(Runs::contained(spawn));
        }
        let caps = Arc::new(caps);
        let switches = HostSwitches::load(&writer);
        let serving = Arc::new(Serving::new());
        let dispatch = Dispatch::new(state, bundled_grants(), switches, writer, serving)
            .with_agents(Arc::clone(&caps));
        let known = self.base.join("project.id");
        let project = fs::read_to_string(&known).unwrap_or_else(|_| {
            let folder = self.root.file_name().and_then(|name| name.to_str());
            if !self.root.starts_with(self.base.join("projects")) {
                let kept = dispatch.pick(Picking::KeepPlace, &self.root.display().to_string());
                let kept: Value = serde_json::from_slice(&kept).expect("a reply");
                assert_eq!(kept["folder"].as_str(), folder, "{kept}");
            }
            let added = act(
                &dispatch,
                "projects-ui",
                "projects.adopt",
                &json!({ "folder": folder }),
            );
            let id = added["output"]["id"]
                .as_str()
                .unwrap_or_else(|| panic!("{added}"));
            fs::write(&known, id).expect("kept");
            id.to_owned()
        });
        Host {
            dispatch,
            caps,
            project,
            _scope: scope,
        }
    }
}

fn act(dispatch: &Dispatch, plugin: &'static str, capability: &str, input: &Value) -> Value {
    let owned = [
        "project_policy.save",
        "project_policy.save_full_access",
        "projects.move_home",
        "projects.remove",
    ];
    let confirmed = owned
        .contains(&capability)
        .then(|| owner_confirmed(capability));
    let reply = dispatch.call(
        plugin,
        Phase::Act,
        capability,
        input.to_string().as_bytes(),
        confirmed,
    );
    serde_json::from_slice(&reply).expect("a reply")
}

impl Host {
    fn save(&self, level: &str, version: u64) -> Value {
        let mut input = json!({
            "project": self.project,
            "policy": format!(r#"{{"access":"{level}","toolchains":[]}}"#),
            "read_paths": [], "hidden_paths": [], "version": version.to_string(),
        });
        let capability = match level {
            "full" => {
                input["access_warning"] = json!(FULL_ACCESS_WARNING);
                "project_policy.save_full_access"
            }
            _ => "project_policy.save",
        };
        act(&self.dispatch, "project-ui", capability, &input)
    }

    fn pick(&self, picking: Picking, value: &str) -> Value {
        serde_json::from_slice(&self.dispatch.pick(picking, value)).expect("a reply")
    }

    fn moved(&self) -> Value {
        let plan = self.pick(Picking::PlanProjectMove, &self.project);
        if plan["refused"].is_string() {
            return plan;
        }
        let value = json!([self.project, plan["source"], plan["target"], "move"]);
        self.pick(Picking::MoveProject, &value.to_string())
    }
}

/// The terminal of a project's editor in which programs left their process group.
struct Left {
    bridge: Bridge,
    session: Vec<u8>,
    terminal: String,
    sockets: tempfile::TempDir,
}

impl Left {
    /// Opens a terminal as the editor's extension does and starts a program in it that leaves by
    /// each of the ways.
    fn by(host: &Host, place: &Place, level: &str) -> Self {
        let saved = host.save(level, 1);
        assert!(saved["output"].is_string(), "{saved}");
        fs::write(place.root.join("escape.pl"), ESCAPE).expect("the program");
        let held = tempfile::Builder::new()
            .prefix("ca-ed-")
            .tempdir_in("/tmp")
            .expect("a folder");
        let top = held.path().canonicalize().expect("a real folder");
        let caps = host.caps.clone();
        let bridge = Bridge::open(&top, &top, &host.project, &place.root, caps).expect("a bridge");
        let token = session(&bridge);
        let open = json!({ "level": level, "rows": 24, "cols": 200 });
        let opened = ask(&bridge, &token, "ide.terminal_open", open);
        let terminal = opened["data"]["terminal"].as_str();
        let left = Self {
            terminal: terminal.unwrap_or_else(|| panic!("{opened}")).to_owned(),
            bridge,
            session: token,
            sockets: held,
        };
        for way in WAYS {
            let (root, other) = (place.root.display(), place.other());
            let line = format!(
                "/usr/bin/perl escape.pl {way} {root} {} &\r",
                other.display()
            );
            let data_hex: String = line.bytes().map(|byte| format!("{byte:02x}")).collect();
            let input = json!({ "terminal": left.terminal, "data_hex": data_hex });
            let typed = left.ask("ide.terminal_input", input);
            assert_eq!(typed["kind"], "ok", "{typed}");
            assert!(started(&place.root, way), "{way} never ran");
        }
        left
    }

    fn ask(&self, name: &str, args: Value) -> Value {
        ask(&self.bridge, &self.session, name, args)
    }

    fn close(&self) -> Value {
        self.ask("ide.terminal_close", json!({ "terminal": self.terminal }))
    }
}

/// The processes of a way that run, by the numbers each wrote itself into the project.
fn running(root: &Path, way: &str) -> Vec<i32> {
    let text = fs::read_to_string(root.join(format!("{way}.pids"))).unwrap_or_default();
    let numbers = text.lines().filter_map(|line| line.parse().ok());
    numbers
        .filter(|pid| crazyagent_macos_fs::process_ids(*pid).is_some())
        .collect()
}

fn started(root: &Path, way: &str) -> bool {
    poll_until(Instant::now() + WAIT, || {
        root.join(format!("{way}.beat")).exists() && !running(root, way).is_empty()
    })
}

/// The ways whose program still runs, once each has had its time to be gone.
fn living(root: &Path) -> Vec<&'static str> {
    let left = || {
        WAYS.into_iter()
            .filter(|way| !running(root, way).is_empty())
    };
    let _ = poll_until(Instant::now() + Duration::from_secs(2), || {
        left().next().is_none()
    });
    left().collect()
}

/// An end of a terminal: what the owner does and, when that is done, whether the host says that all
/// of it has ended.
type End = fn(&Host, &Left, &Place) -> bool;

/// Whether a reply is what an end confirms. Every other one must be the given refusal.
fn confirmed(reply: &Value, done: &str, code: &str) -> bool {
    assert!(
        !reply[done].is_null() || reply.to_string().contains(code),
        "{reply}"
    );
    !reply.to_string().contains(code)
}

/// Whether the project's activity names no terminal whose end is not known.
fn all_told(host: &Host) -> bool {
    let page = host.caps.activity(PLUGIN, host.project.clone(), 0);
    let rows = page.expect("the activity").items;
    !rows.iter().any(|row| row.kind == "end_unknown")
}

const ENDS: [(&str, End); 5] = [
    ("close", |_, left, _| {
        let closed = left.close();
        assert!(closed["kind"] == "ok" || closed["code"] == "agents_stop_unconfirmed");
        closed["kind"] == "ok"
    }),
    ("lower", |host, _, _| {
        let saved = host.save("sandboxed", 2);
        assert!(saved["output"].is_string(), "{saved}");
        all_told(host)
    }),
    ("move", |host, left, place| {
        assert_eq!(host.moved()["refused"], "projects_move_terminals");
        let closed = left.close();
        let moved = host.moved();
        assert_eq!(moved["done"], true, "{moved}");
        std::os::unix::fs::symlink(place.base.join("projects/alpha"), &place.root).expect("a link");
        closed["kind"] == "ok"
    }),
    ("remove", |host, _, _| {
        let input = json!({ "project": host.project });
        let gone = act(&host.dispatch, "project-ui", "projects.remove", &input);
        confirmed(&gone, "output", "projects_terminals_unended")
    }),
    ("stop", |host, _, _| match host.caps.close(true) {
        Ok(()) => true,
        Err(refusal) => {
            assert!(format!("{refusal:?}").contains("agents_stop_unconfirmed"));
            false
        }
    }),
];

/// Ends a terminal in which a program left its process group by every way, and looks for what
/// lives on. Output: whether the host said that all had ended.
fn ends(level: &str, name: &str, end: End) -> bool {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    let left = Left::by(&host, &place, level);
    for way in WAYS {
        assert!(
            !running(&place.root, way).is_empty(),
            "{way} ended by itself"
        );
    }
    let confirmed = end(&host, &left, &place);
    if confirmed {
        let living = living(&place.root);
        assert!(living.is_empty(), "{level} {name}: {living:?} lives on");
    }
    confirmed
}

#[test]
fn every_end_of_a_confined_editor_terminal_ends_what_left_its_group() {
    for (name, end) in ENDS {
        assert!(ends("own_branch", name, end), "{name}");
    }
}

/// A process another program detaches in the same moment makes an end say it cannot tell, so the
/// row asks again until one is confirmed.
#[test]
fn every_end_of_a_full_access_editor_terminal_ends_what_left_its_group_or_says_it_cannot_tell() {
    for (name, end) in ENDS {
        assert!((0..10).any(|_| ends("full", name, end)), "{name}");
    }
}

/// What [`host_to_kill`] prints once it runs, before the folder of its sockets.
const UP: &str = "HOST UP ";

/// The host of [`a_host_that_is_killed_leaves_nothing_of_a_confined_editor_terminal`], which its row
/// kills.
fn host_to_kill(base: &str) {
    let place = Place::at(Path::new(base), "kept/alpha");
    let host = place.host();
    let left = Left::by(&host, &place, "own_branch");
    println!("{UP}{}", left.sockets.path().display());
    let (_held, over) = std::sync::mpsc::channel::<()>();
    let _ = over.recv_timeout(WAIT);
}

#[test]
fn a_host_that_is_killed_leaves_nothing_of_a_confined_editor_terminal() {
    if let Ok(base) = std::env::var(PLACE) {
        return host_to_kill(&base);
    }
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let mut host = Command::new(std::env::current_exe().expect("this binary"));
    host.args([
        "a_host_that_is_killed_leaves_nothing_of_a_confined_editor_terminal",
        "--nocapture",
    ])
    .env(PLACE, held.path())
    .stdout(Stdio::piped());
    let mut host = spawn_gate::spawn(&mut host).expect("the host");
    let out = BufReader::new(host.stdout.take().expect("its output"));
    let mut lines = out.lines().map_while(Result::ok);
    let sockets = lines.find_map(|line| Some(line.split_once(UP)?.1.to_owned()));
    let sockets = sockets.expect("no host");
    host.kill().expect("killed");
    host.wait().expect("gone");
    fs::remove_dir_all(sockets).expect("its sockets");
    assert_eq!(living(&place.root), Vec::<&str>::new());
    let again = place.host();
    assert_eq!(
        again.moved()["refused"],
        "projects_terminals_unended",
        "a host that starts again cannot know it"
    );
}

/// A project whose closed terminal may have left something running, and the host that says so.
fn unended(root: &str) -> (tempfile::TempDir, Place, Host) {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), root);
    let host = place.host_ending(Some(unconfirming));
    let saved = host.save("own_branch", 1);
    assert!(saved["output"].is_string(), "{saved}");
    let size = kernel_processes::exec::Size { rows: 24, cols: 80 };
    let level = kernel_sandbox::policy::AgentAccess::OwnBranch;
    let id = host.caps.editor_shell(&host.project, level, None, size);
    let close = crate::agents::terminal::Action::Close {
        id: id.expect("a terminal"),
    };
    host.caps.terminal(close).expect_err("unconfirmed");
    (held, place, host)
}

#[test]
fn a_project_stays_while_something_of_its_confined_editor_terminal_may_still_run() {
    const CODE: &str = "projects_terminals_unended";
    let (_held, place, host) = unended("kept/alpha");
    assert_eq!(host.moved()["refused"], CODE);
    let next = place.base.join("next").display().to_string();
    assert_eq!(host.pick(Picking::MoveHome, &next)["refused"], CODE);
    let input = json!({ "project": host.project });
    let gone = act(&host.dispatch, "project-ui", "projects.remove", &input);
    assert_eq!(gone["refusal"]["code"], CODE, "{gone}");
    assert!(
        host.save("sandboxed", 2)["output"].is_string(),
        "it is still there"
    );
    assert!(place.root.join(".git").is_dir());

    let (_held, place, host) = unended("projects/alpha");
    let shown = host.pick(Picking::PlanTrash, &host.project);
    let value = json!([host.project, shown["path"]]).to_string();
    assert_eq!(host.pick(Picking::Trash, &value)["refused"], CODE);
    assert!(place.root.is_dir());
}

#[test]
fn a_removal_the_owner_did_not_confirm_closes_no_terminal() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    let left = Left::by(&host, &place, "own_branch");
    let input = json!({ "project": host.project }).to_string();
    let call = "projects.remove";
    let asked = host
        .dispatch
        .call("project-ui", Phase::Act, call, input.as_bytes(), None);
    let asked: Value = serde_json::from_slice(&asked).expect("a reply");
    assert!(asked["output"].is_null(), "{asked}");
    assert_eq!(living(&place.root), WAYS);
    assert_eq!(left.close()["kind"], "ok");
}

#[test]
fn the_projects_folder_stays_while_an_editor_terminal_is_open() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "projects/alpha");
    let host = place.host();
    let next = place.base.join("next").display().to_string();
    let planned = host.pick(Picking::MoveHome, &next);
    let moved = json!({ "target": planned["pick"] });
    let left = Left::by(&host, &place, "own_branch");
    let open = "home_move_terminals_open";
    assert_eq!(host.pick(Picking::MoveHome, &next)["refused"], open);
    let refused = act(&host.dispatch, "settings-ui", "projects.move_home", &moved);
    assert_eq!(refused["refusal"]["code"], open, "{refused}");
    assert_eq!(left.close()["kind"], "ok");
    assert!(host.pick(Picking::MoveHome, &next)["pick"].is_string());
}

/// Opens the project's editor, which starts a program as a task of its own.
fn editing(place: &Place, host: &Host, level: &str) {
    let saved = host.save(level, 1);
    assert!(saved["output"].is_string(), "{saved}");
    fs::write(place.root.join("escape.pl"), ESCAPE).expect("the program");
    let state = layout_of(&place.env).state_root().to_path_buf();
    install(&state, EDITOR);
    let data = state
        .join("ide/project")
        .join(&host.project)
        .join("server-data");
    fs::create_dir_all(&data).expect("its data");
    let (root, other) = (place.root.display(), place.other());
    let task = format!("{root}/escape.pl\ndouble\n{root}\n{}\n", other.display());
    fs::write(data.join("task"), task).expect("the task");
    let asked = |verb: &str| -> Value {
        let action = json!({ "do": verb, "project": host.project });
        serde_json::from_slice(&host.dispatch.editor(action)).expect("a reply")
    };
    asked("open");
    let mut last = Value::Null;
    let up = poll_until(Instant::now() + WAIT, || {
        last = asked("progress");
        last["running"] == true
    });
    assert!(up, "{last}");
    assert!(started(&place.root, "double"), "the task never ran");
}

/// Moves a project, or the projects folder it is in, while its editor runs, and looks for what a task
/// of that editor started. Output: whether the host took the editor for ended and moved it.
fn moves_from_under_an_editor(root: &str, level: &str) -> bool {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), root);
    let host = place.host();
    editing(&place, &host, level);
    fs::copy(place.root.join("double.pids"), place.base.join("kept.pids")).expect("their numbers");
    let moved = if root.starts_with("projects") {
        let next = place.base.join("next").display().to_string();
        let target = json!({ "target": host.pick(Picking::MoveHome, &next)["pick"] });
        act(&host.dispatch, "settings-ui", "projects.move_home", &target)
    } else {
        host.moved()
    };
    if moved.to_string().contains("projects_editor_unended") {
        assert!(place.root.is_dir(), "{moved}");
        return false;
    }
    assert!(!place.root.exists(), "{moved}");
    let left = running(&place.base, "kept");
    assert!(
        left.is_empty(),
        "{root} {level}: {left:?} outlived the move"
    );
    true
}

#[test]
fn a_move_ends_the_editor_first_with_what_its_tasks_started() {
    for root in ["kept/alpha", "projects/alpha"] {
        assert!(moves_from_under_an_editor(root, "own_branch"), "{root}");
    }
    let confirmed = (0..10).any(|_| moves_from_under_an_editor("kept/alpha", "full"));
    assert!(confirmed, "no end was confirmed");
}

#[test]
fn a_project_stays_while_something_of_its_editor_may_still_run() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    let code = "projects_editor_unended";
    editing(&place, &host, "own_branch");
    unconfirm(&host.dispatch.editor_host(), &host.project);
    assert_eq!(host.moved()["refused"], code);
    let input = json!({ "project": host.project });
    let gone = act(&host.dispatch, "project-ui", "projects.remove", &input);
    assert_eq!(gone["refusal"]["code"], code, "{gone}");
    let next = place.base.join("next").display().to_string();
    let target = json!({ "target": host.pick(Picking::MoveHome, &next)["pick"] });
    let moved = act(&host.dispatch, "settings-ui", "projects.move_home", &target);
    assert_eq!(moved["refusal"]["code"], code, "{moved}");
    assert!(place.root.is_dir());
}
