use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kernel_processes::exec::{Containment, Unconfirmed};
use kernel_processes::finding::Places;
use kernel_processes::spawn_gate;
use serde_json::{Value, json};

use crate::agents::AgentCaps;
use crate::agents::host::HostProjects;
use crate::agents::terminal::{Action, Answer};
use crate::agents::tests::{Counted, PLUGIN, git, layout_of};
use crate::daemon::dispatch::{Dispatch, Phase, Picking};
use crate::editor::bridge::tests::{ask, ask_at, session, session_at};
use crate::editor::bridge::{Bridge, CAPABILITY};
use crate::editor::serve::tests::{install, unconfirm};
use crate::editor::server::tests::end_warden;
use crate::gateway::bundled_grants;
use crate::layout::{LayoutScope, host_finding_seed};
use crate::poll_support::poll_until;
use crate::project_policy::FULL_ACCESS_WARNING;
use crate::projects_served_tests::owner_confirmed;
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;
use sdk::generated::agents::Provide;

mod lowered;

const WAIT: Duration = Duration::from_secs(60);
const PLACE: &str = "CRAZYAGENT_TEST_EDITOR_TERMINAL";

/// Starts a program that writes until a minute is over or its folder has a file `over`: into a file of
/// the folder it is given and one of another folder, each by its full path. Inputs: the way it
/// leaves the terminal, the folder and the other one. `nohup` stays in its process group, `setsid`
/// leaves it and stays a child of this command, `double` has lost its parent, and `again` is a pair
/// of which each starts the other again.
const ESCAPE: &str = r#"use POSIX ();
use Time::HiRes qw(time sleep);
my ($way, $top, $other) = @ARGV;
my $until = time + 60;
sub over { time >= $until || -e "$top/over" }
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
        if ($next) { close $wait; beat() until over(); POSIX::_exit(0) }
        close $held; note(); sysread($wait, my $gone, 1);
        POSIX::_exit(0) if over();
    }
    POSIX::_exit(0);
}
if ($way eq 'nohup') { note(); beat() until over(); exit 0 }
my $first = fork() // die;
if ($first) { waitpid($first, 0) if $way ne 'setsid'; sleep 0.01 until -s "$top/$way.beat"; print "le", "ft\n"; waitpid($first, 0); exit 0 }
leave();
if ($way ne 'setsid') { POSIX::_exit(0) if fork(); note() }
again() if $way eq 'again';
beat() until over();
"#;

const WAYS: [&str; 4] = ["nohup", "setsid", "double", "again"];

/// The ways of [`WAYS`] whose program a Full access terminal leaves alone when it ends: what the
/// owner detached from it for good.
const DETACHED: [&str; 2] = ["double", "again"];

/// A stand-in editor that starts the program of [`ESCAPE`] named in its data folder's `task`, as a task
/// of the editor does, writes its temp folder's path into `tmpdir` and its number into `leader`, and
/// then listens on its `--port`.
const EDITOR: &str = r#"#!/usr/bin/perl
use IO::Socket::INET;
my %a; $a{$ARGV[$_]} = $ARGV[$_+1] for 0..$#ARGV-1;
alarm 60;
open(my $at, '>', 'tmpdir') or die; print $at $ENV{TMPDIR}; close $at;
open(my $own, '>', 'leader') or die; print $own $$; close $own;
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
        let caps = Arc::new(caps.expect("the provider"));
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

/// Where a project's terminal is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    Tab,
    Editor,
}

/// A way to the host for an editor's extension, and the folder of its socket.
struct Extension {
    bridge: Bridge,
    session: Vec<u8>,
    sockets: tempfile::TempDir,
}

/// The terminal of a project in which programs were started that leave it.
struct Left<'a> {
    host: &'a Host,
    extension: Option<Extension>,
    terminal: String,
}

/// The command line that starts the program of [`ESCAPE`]. Inputs: the way, the folder of the
/// program, the one it writes into and the other one.
fn escaping(way: &str, program: &Path, top: &Path, other: &Path) -> String {
    let nohup = if way == "nohup" {
        "/usr/bin/nohup "
    } else {
        ""
    };
    let (program, top, other) = (program.display(), top.display(), other.display());
    format!("{nohup}/usr/bin/perl {program}/escape.pl {way} {top} {other} 2>/dev/null &\r")
}

fn hex(text: &str) -> String {
    text.bytes().map(|byte| format!("{byte:02x}")).collect()
}

impl<'a> Left<'a> {
    /// Opens a terminal as a tab of the app or as the editor's extension does, and starts a program
    /// in it by each of the ways.
    fn by(host: &'a Host, place: &Place, level: &str, shown: Shown) -> Self {
        let left = Self::open(host, place, level, shown);
        left.starts(place);
        left
    }

    /// [`Self::by`] for a confined terminal of the editor whose warden, which ends everything in its
    /// sandbox, was ended before the programs started. So its close cannot be confirmed.
    fn unguarded(host: &'a Host, place: &Place) -> Self {
        let left = Self::open(host, place, "own_branch", Shown::Editor);
        left.unguards(place);
        left.starts(place);
        left
    }

    /// Ends the warden of the terminal's shell.
    fn unguards(&self, place: &Place) {
        let file = place.root.join("shell.pid");
        self.typed("echo $$ > shell.part && mv shell.part shell.pid\r");
        assert!(poll_until(Instant::now() + WAIT, || file.exists()));
        let shell = fs::read_to_string(file).expect("its number");
        let shell = shell.trim().parse().expect("a number");
        end_warden(shell, &[]);
    }

    fn open(host: &'a Host, place: &Place, level: &str, shown: Shown) -> Self {
        let saved = host.save(level, 1);
        assert!(saved["output"].is_string(), "{saved}");
        Self::shown(host, place, level, shown)
    }

    /// [`Self::open`] under the choices that are saved already.
    fn shown(host: &'a Host, place: &Place, level: &str, shown: Shown) -> Self {
        fs::write(place.root.join("escape.pl"), ESCAPE).expect("the program");
        let (rows, cols) = (24, 200);
        let (terminal, extension) = match shown {
            Shown::Tab => {
                let project = host.project.clone();
                let opened = host.caps.terminal(Action::Shell {
                    project,
                    rows,
                    cols,
                });
                let Ok(Answer::Opened(id)) = opened else {
                    panic!("{opened:?}");
                };
                (id, None)
            }
            Shown::Editor => {
                let sockets = tempfile::Builder::new()
                    .prefix("ca-ed-")
                    .tempdir_in("/tmp")
                    .expect("a folder");
                let top = sockets.path().canonicalize().expect("a real folder");
                let caps = host.caps.clone();
                let bridge =
                    Bridge::open(&top, &top, &host.project, &place.root, caps).expect("a bridge");
                let session = session(&bridge);
                let open = json!({ "level": level, "rows": rows, "cols": cols });
                let opened = ask(&bridge, &session, "ide.terminal_open", open);
                let id = opened["data"]["terminal"].as_str();
                let id = id.unwrap_or_else(|| panic!("{opened}")).to_owned();
                let extension = Extension {
                    bridge,
                    session,
                    sockets,
                };
                (id, Some(extension))
            }
        };
        Self {
            host,
            extension,
            terminal,
        }
    }

    fn starts(&self, place: &Place) {
        for way in WAYS {
            self.typed(&escaping(way, &place.root, &place.root, &place.other()));
            assert!(started(&place.root, way), "{way} never ran");
        }
    }

    fn typed(&self, line: &str) {
        let data_hex = hex(line);
        match &self.extension {
            Some(extension) => {
                let input = json!({ "terminal": self.terminal, "data_hex": data_hex });
                let typed = extension.ask("ide.terminal_input", input);
                assert_eq!(typed["kind"], "ok", "{typed}");
            }
            None => {
                let id = self.terminal.clone();
                let typed = self.host.caps.terminal(Action::Input { id, data_hex });
                assert_eq!(typed, Ok(Answer::Done));
            }
        }
    }

    /// Closes the terminal where it is shown. Output: whether the host says that all of it that may
    /// not go on has ended.
    fn close(&self) -> bool {
        let refused = match &self.extension {
            Some(extension) => {
                let closed = json!({ "terminal": self.terminal });
                let closed = extension.ask("ide.terminal_close", closed);
                (closed["kind"] != "ok").then(|| closed.to_string())
            }
            None => {
                let id = self.terminal.clone();
                let closed = self.host.caps.terminal(Action::Close { id });
                closed.err().map(|refusal| format!("{refusal:?}"))
            }
        };
        if let Some(refused) = &refused {
            assert!(refused.contains("agents_stop_unconfirmed"), "{refused}");
        }
        refused.is_none()
    }
}

impl Extension {
    fn ask(&self, name: &str, args: Value) -> Value {
        ask(&self.bridge, &self.session, name, args)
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
type End = fn(&Host, &Left<'_>, &Place) -> bool;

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

/// The end of a terminal the editor has not read for 30 s, which no tab of the app has.
const UNREAD: &str = "unread";

const ENDS: [(&str, End); 6] = [
    ("close", |_, left, _| left.close()),
    (UNREAD, |host, left, _| {
        let served = left.extension.as_ref().expect("an editor").bridge.served();
        served.sweep(Instant::now() + Duration::from_secs(29));
        let read = |id: &str| {
            let id = id.to_owned();
            host.caps.terminal(Action::Read { id, from: 0 }).is_ok()
        };
        assert!(read(&left.terminal), "it was read within the time");
        served.sweep(Instant::now() + Duration::from_secs(31));
        assert!(!read(&left.terminal), "nobody read it");
        left.host.caps.terminals_left(Some(&host.project)).is_none()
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
        closed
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

/// Ends a terminal in which a program left by every way. Inputs: where it is shown, its level and
/// the end. Output: the ways whose program lives on, each of which is ended then.
fn outlived(shown: Shown, level: &str, name: &str, end: End) -> Vec<&'static str> {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    let left = Left::by(&host, &place, level, shown);
    for way in WAYS {
        assert!(
            !running(&place.root, way).is_empty(),
            "{way} ended by itself"
        );
    }
    assert!(end(&host, &left, &place), "{shown:?} {level} {name}");
    let living = living(&place.root);
    over(&place.root);
    living
}

/// Has every program of [`ESCAPE`] that writes into a folder end, and waits for it.
fn over(top: &Path) {
    fs::write(top.join("over"), "").expect("the word to end");
    let ended = poll_until(Instant::now() + WAIT, || {
        WAYS.into_iter().all(|way| running(top, way).is_empty())
    });
    assert!(ended, "a program of the row still runs");
}

#[test]
fn every_end_of_a_confined_editor_terminal_ends_what_left_its_group() {
    for (name, end) in ENDS {
        let living = outlived(Shown::Editor, "own_branch", name, end);
        assert!(living.is_empty(), "{name}: {living:?} lives on");
    }
}

#[test]
fn every_end_of_a_full_access_terminal_leaves_what_the_owner_detached_alone_in_a_tab_and_the_editor()
 {
    for (name, end) in ENDS {
        for shown in [Shown::Tab, Shown::Editor] {
            if (shown, name) != (Shown::Tab, UNREAD) {
                let living = outlived(shown, "full", name, end);
                assert_eq!(living, DETACHED, "{shown:?} {name}");
            }
        }
    }
}

/// What [`host_to_kill`] prints once it runs, before the folder of its sockets.
const UP: &str = "HOST UP ";

/// What [`host_to_kill`] leaves running: a terminal with its warden or without, or an editor without.
const LEAVES: &str = "CRAZYAGENT_TEST_LEAVES";

/// The host of [`what_a_killed_host_left_in_a_sandbox_ends_by_itself_or_at_the_next_start`], which its
/// row kills.
fn host_to_kill(base: &str) {
    let place = Place::at(Path::new(base), "kept/alpha");
    let host = place.host();
    let leaves = std::env::var(LEAVES).expect("what it leaves");
    let left = match leaves.as_str() {
        "guarded" => Some(Left::by(&host, &place, "own_branch", Shown::Editor)),
        "unguarded" => Some(Left::unguarded(&host, &place)),
        _ => None,
    };
    let sockets = match &left {
        Some(left) => {
            let extension = left.extension.as_ref().expect("an editor");
            extension.sockets.path().display().to_string()
        }
        None => {
            editing(&place, &host, "own_branch");
            let data = lowered::unguarded_editor(&place, &host);
            fs::read_to_string(data.join("tmpdir")).expect("its temp folder")
        }
    };
    println!("{UP}{sockets}");
    let (_held, over) = std::sync::mpsc::channel::<()>();
    let _ = over.recv_timeout(WAIT);
}

#[test]
fn what_a_killed_host_left_in_a_sandbox_ends_by_itself_or_at_the_next_start() {
    if let Ok(base) = std::env::var(PLACE) {
        return host_to_kill(&base);
    }
    for leaves in ["guarded", "unguarded", "editor"] {
        let held = tempfile::tempdir().expect("a folder");
        let place = Place::at(held.path(), "kept/alpha");
        let mut host = Command::new(std::env::current_exe().expect("this binary"));
        host.args([
            "what_a_killed_host_left_in_a_sandbox_ends_by_itself_or_at_the_next_start",
            "--nocapture",
        ])
        .env(PLACE, held.path())
        .env(LEAVES, leaves)
        .stdout(Stdio::piped());
        let mut host = spawn_gate::spawn(&mut host).expect("the host");
        let out = BufReader::new(host.stdout.take().expect("its output"));
        let mut lines = out.lines().map_while(Result::ok);
        let sockets = lines.find_map(|line| Some(line.split_once(UP)?.1.to_owned()));
        let sockets = sockets.expect("no host");
        host.kill().expect("killed");
        host.wait().expect("gone");
        fs::remove_dir_all(sockets).expect("its sockets");
        assert_eq!(living(&place.root).is_empty(), leaves == "guarded");
        let host = place.host();
        host.dispatch.at_start();
        let ended = poll_until(Instant::now() + WAIT, || {
            WAYS.iter().all(|way| running(&place.root, way).is_empty())
        });
        let left = living(&place.root);
        assert!(ended, "{leaves}: {left:?} outlived the next start");
        assert_eq!(host.moved()["done"], true, "{leaves}");
    }
}

/// Copies the numbers the programs wrote to where a move of the project does not take them.
fn kept_numbers(place: &Place, ways: &[&str]) {
    let kept = place.base.join("numbers");
    fs::create_dir_all(&kept).expect("a folder");
    for way in ways {
        let name = format!("{way}.pids");
        fs::copy(place.root.join(&name), kept.join(name)).expect("their numbers");
    }
}

/// A project whose closed terminal left programs running, and its host.
fn unended(root: &str) -> (tempfile::TempDir, Place, Host) {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), root);
    let host = place.host();
    let left = Left::unguarded(&host, &place);
    assert!(!left.close(), "the end was confirmed");
    drop(left);
    assert_eq!(living(&place.root), DETACHED);
    kept_numbers(&place, &WAYS);
    (held, place, host)
}

/// The folder around the home of a project's confined terminals.
fn shell_folder(place: &Place, host: &Host) -> PathBuf {
    let state = layout_of(&place.env).state_root().to_path_buf();
    state.join("ide-shell").join(&host.project)
}

/// Each way a project or the folder it is in goes, by the owner's act, and where the project was.
type Going = fn(&Place, &Host) -> Value;

fn home_moved(place: &Place, host: &Host) -> Value {
    let next = place.base.join("next").display().to_string();
    let planned = host.pick(Picking::MoveHome, &next);
    if planned["refused"].is_string() {
        return planned;
    }
    let target = json!({ "target": planned["pick"] });
    act(&host.dispatch, "settings-ui", "projects.move_home", &target)
}

fn removed(_: &Place, host: &Host) -> Value {
    let input = json!({ "project": host.project });
    act(&host.dispatch, "project-ui", "projects.remove", &input)
}

fn trashed(_: &Place, host: &Host) -> Value {
    let shown = host.pick(Picking::PlanTrash, &host.project);
    let value = json!([host.project, shown["path"]]).to_string();
    host.pick(Picking::Trash, &value)
}

const GOINGS: [(&str, &str, Going); 4] = [
    ("move", "kept/alpha", |_, host| host.moved()),
    ("home", "projects/alpha", home_moved),
    ("remove", "kept/alpha", removed),
    ("trash", "projects/alpha", trashed),
];

#[test]
fn what_a_closed_editor_terminal_left_running_ends_when_its_project_goes() {
    for (name, root, goes) in GOINGS {
        let (_held, place, host) = unended(root);
        let gone = goes(&place, &host);
        assert!(!refused(&gone), "{name}: {gone}");
        let left = living(&place.base.join("numbers"));
        assert!(left.is_empty(), "{name}: {left:?} lives on");
    }
}

fn refused(reply: &Value) -> bool {
    reply["refused"].is_string() || reply["refusal"].is_object()
}

#[test]
fn a_project_stays_only_while_it_cannot_be_told_what_its_closed_terminal_left() {
    const CODE: &str = "projects_terminals_unended";
    for (name, root, goes) in GOINGS {
        let (_held, place, host) = unended(root);
        let (folder, aside) = (shell_folder(&place, &host), place.base.join("aside"));
        fs::rename(&folder, &aside).expect("aside");
        fs::write(&folder, "").expect("a file in its place");
        let stays = goes(&place, &host);
        assert!(stays.to_string().contains(CODE), "{name}: {stays}");
        assert!(place.root.join(".git").is_dir(), "{name}");
        assert_eq!(living(&place.root), DETACHED, "{name}");
        fs::remove_file(&folder).expect("removed");
        fs::rename(&aside, &folder).expect("back");
        let gone = goes(&place, &host);
        assert!(!refused(&gone), "{name}: {gone}");
        let left = living(&place.base.join("numbers"));
        assert!(left.is_empty(), "{name}: {left:?} lives on");
    }
}

#[test]
fn a_removal_the_owner_did_not_confirm_closes_no_terminal() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    let left = Left::by(&host, &place, "own_branch", Shown::Editor);
    let input = json!({ "project": host.project }).to_string();
    let call = "projects.remove";
    let asked = host
        .dispatch
        .call("project-ui", Phase::Act, call, input.as_bytes(), None);
    let asked: Value = serde_json::from_slice(&asked).expect("a reply");
    assert!(asked["output"].is_null(), "{asked}");
    assert_eq!(living(&place.root), WAYS);
    assert!(left.close());
}

#[test]
fn the_projects_folder_stays_while_an_editor_terminal_is_open() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "projects/alpha");
    let host = place.host();
    let next = place.base.join("next").display().to_string();
    let planned = host.pick(Picking::MoveHome, &next);
    let moved = json!({ "target": planned["pick"] });
    let left = Left::by(&host, &place, "own_branch", Shown::Editor);
    let open = "home_move_terminals_open";
    assert_eq!(host.pick(Picking::MoveHome, &next)["refused"], open);
    let refused = act(&host.dispatch, "settings-ui", "projects.move_home", &moved);
    assert_eq!(refused["refusal"]["code"], open, "{refused}");
    assert!(left.close());
    assert!(host.pick(Picking::MoveHome, &next)["pick"].is_string());
}

/// The private folder of a project's editor.
fn editor_folder(place: &Place, host: &Host) -> PathBuf {
    let state = layout_of(&place.env).state_root().to_path_buf();
    state.join("ide/project").join(&host.project)
}

/// Opens the project's editor, which starts a program of [`ESCAPE`] as a task of its own.
fn editing(place: &Place, host: &Host, level: &str) {
    fs::write(place.root.join("escape.pl"), ESCAPE).expect("the program");
    let (root, other) = (place.root.display(), place.other());
    let task = format!("{root}/escape.pl\ndouble\n{root}\n{}\n", other.display());
    editing_with(place, host, level, &task);
    assert!(started(&place.root, "double"), "the task never ran");
}

/// Opens the project's editor at a level, which runs perl as a task of its own. Input: perl's words,
/// one a line.
fn editing_with(place: &Place, host: &Host, level: &str, task: &str) {
    let saved = host.save(level, 1);
    assert!(saved["output"].is_string(), "{saved}");
    install(layout_of(&place.env).state_root(), EDITOR);
    let data = editor_folder(place, host).join("server-data");
    fs::create_dir_all(&data).expect("its data");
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
fn a_project_stays_only_while_it_cannot_be_told_what_its_editor_left() {
    for (name, root, goes) in GOINGS {
        let held = tempfile::tempdir().expect("a folder");
        let place = Place::at(held.path(), root);
        let host = place.host();
        editing(&place, &host, "own_branch");
        kept_numbers(&place, &["double"]);
        let folder = editor_folder(&place, &host);
        let (data, aside) = (folder.join("server-data"), folder.join("aside"));
        let leader = fs::read_to_string(data.join("leader")).expect("its number");
        end_warden(leader.trim().parse().expect("a number"), &[]);
        fs::rename(&data, &aside).expect("aside");
        fs::write(&data, "").expect("a file in its place");
        let stays = goes(&place, &host);
        let code = "projects_editor_unended";
        assert!(stays.to_string().contains(code), "{name}: {stays}");
        assert!(place.root.is_dir(), "{name}");
        fs::remove_file(&data).expect("removed");
        fs::rename(&aside, &data).expect("back");
        let gone = goes(&place, &host);
        assert!(!refused(&gone), "{name}: {gone}");
        let left = living(&place.base.join("numbers"));
        assert!(left.is_empty(), "{name}: {left:?} lives on");
    }
}

#[test]
fn no_editor_opens_in_a_folder_while_it_goes() {
    for (name, root) in [
        ("move", "kept/alpha"),
        ("home", "projects/alpha"),
        ("trash", "projects/alpha"),
    ] {
        let held = tempfile::tempdir().expect("a folder");
        let place = Place::at(held.path(), root);
        let host = place.host();
        install(layout_of(&place.env).state_root(), EDITOR);
        let plan = |picking, value: &str| host.pick(picking, value);
        let next = place.base.join("next").display().to_string();
        let value = match name {
            "move" => {
                let plan = plan(Picking::PlanProjectMove, &host.project);
                json!([host.project, plan["source"], plan["target"], "move"])
            }
            "home" => json!({ "target": plan(Picking::MoveHome, &next)["pick"] }),
            _ => json!([
                host.project,
                plan(Picking::PlanTrash, &host.project)["path"]
            ]),
        };
        let goes = || match name {
            "move" => host.pick(Picking::MoveProject, &value.to_string()),
            "home" => act(&host.dispatch, "settings-ui", "projects.move_home", &value),
            _ => host.pick(Picking::Trash, &value.to_string()),
        };
        let editor = host.dispatch.editor_host();
        let asked = || -> Value {
            let action = json!({ "do": "open", "project": host.project });
            serde_json::from_slice(&host.dispatch.editor(action)).expect("a reply")
        };
        let gone = std::thread::scope(|scope| {
            let going = host.dispatch.holding_the_store(|| {
                let going = scope.spawn(goes);
                let kept = || editor.kept_closed(&host.project);
                assert!(poll_until(Instant::now() + WAIT, kept), "{name}");
                assert_eq!(asked()["refused"], "projects_moving", "{name}");
                going
            });
            going.join().expect("an answer")
        });
        assert!(!refused(&gone), "{name}: {gone}");
        assert!(!editor.kept_closed(&host.project), "{name}");
        let opened = asked();
        match name {
            "trash" => assert!(refused(&opened), "{opened}"),
            _ => assert_eq!(opened["starting"], true, "{name}: {opened}"),
        }
    }
}

/// What asks for a program that no stop ends, by its number.
struct Resisting(crate::agents::tests::detached::Detached);

impl Containment for Resisting {
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        (!self.0.running()).then_some(()).ok_or("it runs")
    }

    fn end_or_keep(self: Box<Self>) -> Result<(), Unconfirmed> {
        match self.0.running() {
            true => Err(("it runs", Some(self))),
            false => Ok(()),
        }
    }

    fn named(&self) -> Vec<String> {
        let named = crazyagent_macos_fs::named(self.0.pid());
        named.into_iter().collect()
    }
}

#[test]
fn a_program_an_editor_left_is_named_and_the_project_moves_once_it_ended() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    editing(&place, &host, "own_branch");
    over(&place.root);
    let mut program = Command::new("/bin/sleep");
    let mut program = spawn_gate::spawn(program.arg("60")).expect("a program");
    let pid = program.id().cast_signed();
    let ends = Box::new(Resisting(crate::agents::tests::detached::Detached::of(pid)));
    unconfirm(&host.dispatch.editor_host(), &host.project, ends);
    for _ in 0..2 {
        assert_eq!(host.moved()["refused"], "projects_editor_unended");
    }
    let page = host.caps.activity(PLUGIN, host.project.clone(), 0);
    let rows = page.expect("the activity").items;
    let told: Vec<&str> = rows
        .iter()
        .filter(|row| row.kind == "end_unknown")
        .map(|row| row.text.as_str())
        .collect();
    let words = format!(
        "CrazyAgent found a program that this project's editor may have left running: sleep (process {pid}). Quit it, then try again"
    );
    assert_eq!(told, [words]);
    program.kill().expect("quit");
    program.wait().expect("gone");
    let moved = host.moved();
    assert_eq!(moved["done"], true, "{moved}");
}

#[test]
fn the_end_of_an_editor_leaves_what_the_owner_detached_from_its_full_access_terminal_alone() {
    let held = tempfile::tempdir().expect("a folder");
    let place = Place::at(held.path(), "kept/alpha");
    let host = place.host();
    editing(&place, &host, "full");
    let folder = editor_folder(&place, &host);
    let tmp = fs::read_to_string(folder.join("server-data/tmpdir")).expect("its temp folder");
    let socket = Path::new(&tmp).join(kernel_sandbox::editor::BRIDGE_SOCKET);
    let token = session_at(&socket, &folder.join(CAPABILITY));
    let open = json!({ "level": "full", "rows": 24, "cols": 200 });
    let opened = ask_at(&socket, &token, "ide.terminal_open", open);
    let id = opened["data"]["terminal"]
        .as_str()
        .unwrap_or_else(|| panic!("{opened}"));
    let own = place.base.join("own");
    fs::create_dir_all(&own).expect("a folder");
    let data_hex = hex(&escaping("double", &place.root, &own, &place.other()));
    let input = json!({ "terminal": id, "data_hex": data_hex });
    let typed = ask_at(&socket, &token, "ide.terminal_input", input);
    assert_eq!(typed["kind"], "ok", "{typed}");
    assert!(started(&own, "double"), "the owner's program never ran");

    let stop = json!({ "do": "stop", "project": host.project });
    let stopped: Value = serde_json::from_slice(&host.dispatch.editor(stop)).expect("a reply");
    let id = id.to_owned();
    let gone = host.caps.terminal(Action::Read { id, from: 0 });
    assert!(gone.is_err(), "the terminal ended with its editor");
    if stopped["refused"].is_null() {
        assert!(living(&place.root).is_empty(), "the task outlived it");
    }
    assert_eq!(living(&own), ["double"]);
    over(&own);
    over(&place.root);
}
