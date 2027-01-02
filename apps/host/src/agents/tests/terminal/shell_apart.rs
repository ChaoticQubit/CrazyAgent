use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use kernel_processes::exec::{Containment, Runs};
use sdk::Refusal;
use sdk::generated::agents::{Provide as _, SignInState};

use super::super::{Case, PLUGIN, git, layout_of};
use super::{Hiding, no_cover};
use crate::agents::AgentCaps;
use crate::agents::Projects;
use crate::agents::terminal::{Action, Answer};
use crate::layout::LayoutScope;
use crate::plain_file::unfollowed;
use crate::poll_support::poll_until;
use crate::project_policy::LaunchPaths;

/// The longest a row waits before it counts an event as never coming.
const NEVER: Duration = Duration::from_secs(120);

/// Ends the thread that waits to open a pipe for writing, however the row is left. A reader
/// lets an open that waits through, and a plain file in the pipe's place lets a later one.
struct Released {
    door: PathBuf,
    writer: mpsc::Receiver<io::Result<fs::File>>,
}

impl Drop for Released {
    fn drop(&mut self) {
        let mut options = fs::File::options();
        let reader = options
            .read(true)
            .custom_flags(unfollowed())
            .open(&self.door);
        let plain = self.door.with_extension("released");
        let _ = fs::write(&plain, "").and_then(|()| fs::rename(plain, &self.door));
        let _ = self.writer.recv_timeout(NEVER);
        drop(reader);
    }
}

#[test]
fn a_call_is_answered_while_a_project_shells_profile_installs() {
    let mut case = Case::new();
    let project = case.project.clone();
    fs::create_dir(project.join("private")).expect("a folder to hide");
    case.caps.projects = Box::new(Hiding(project.clone()));
    let door = project.join(".git/door");
    let made = Command::new("/usr/bin/mkfifo").arg(&door).status();
    assert!(made.expect("mkfifo runs").success());
    git(&project, &["config", "include.path", "door"]);
    let (caps, env) = (&case.caps, &case.env);
    std::thread::scope(|scope| {
        let (opened, shell) = mpsc::channel();
        scope.spawn(move || {
            let _scope = LayoutScope::enter(&layout_of(env));
            let asked = Action::Shell {
                project: "p1".into(),
                rows: 24,
                cols: 80,
            };
            let _ = opened.send(caps.terminal(asked));
        });
        let (reached, waits) = mpsc::channel();
        let shut = door.clone();
        scope.spawn(move || reached.send(fs::File::options().write(true).open(shut)));
        let released = Released {
            door: door.clone(),
            writer: waits,
        };
        let writer = released
            .writer
            .recv_timeout(NEVER)
            .expect("the install reads the door");
        let mut writer = writer.expect("the door opens for writing");
        let (answered, listed) = mpsc::channel();
        scope.spawn(move || answered.send(caps.list(PLUGIN, "p1".into(), 0)));
        let listed = listed.recv_timeout(NEVER);
        let waiting = writer.write_all(b"\n").is_ok();
        let plain = project.join(".git/plain");
        fs::write(&plain, "").expect("an empty file");
        fs::rename(plain, &door).expect("the door stands open");
        drop(writer);
        listed
            .expect("answered while the install waits")
            .expect("a list");
        assert!(
            waiting,
            "the install had ended before the list was answered"
        );
        let shell = shell.recv_timeout(NEVER).expect("the shell is answered");
        let opened = matches!(shell, Ok(Answer::Opened(_)));
        assert!(opened || no_cover(&shell), "{shell:?}");
    });
    case.caps.close(true).expect("closed");
}

/// Tells that a start reached its spawn, and waits to be let through.
type Door = (mpsc::Sender<()>, mpsc::Receiver<()>);

/// The door the next start through [`behind_a_door`] waits at, whichever thread it spawns on, and
/// the turn of the row that set it.
static DOOR: Mutex<Option<Door>> = Mutex::new(None);
static TURN: Mutex<()> = Mutex::new(());

/// Spawns as the agents' table does, after the door a row set opens. A door whose opener is gone
/// opens.
fn behind_a_door(command: &mut Command) -> io::Result<(Child, Option<Box<dyn Containment>>)> {
    let door = DOOR.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some((reached, go)) = door {
        let _ = reached.send(());
        let _ = go.recv();
    }
    kernel_sandbox::profile::warden::contained(command)
}

/// Runs a start on its own thread, held at its spawn while something else is done. Inputs: the
/// scope, the case's variables, the start and what to do meanwhile, which is given the opener.
fn while_it_waits<'scope, T: Send + 'scope>(
    scope: &'scope std::thread::Scope<'scope, '_>,
    env: &'scope [(&'static str, OsString)],
    start: impl FnOnce() -> T + Send + 'scope,
    meanwhile: impl FnOnce(mpsc::Sender<()>),
) -> T {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let (reached, waits) = mpsc::channel();
    let (go, gone) = mpsc::channel();
    let (answered, answer) = mpsc::channel();
    *DOOR.lock().unwrap_or_else(PoisonError::into_inner) = Some((reached, gone));
    scope.spawn(move || {
        let _scope = LayoutScope::enter(&layout_of(env));
        let _ = answered.send(start());
    });
    waits
        .recv_timeout(NEVER)
        .expect("the start reaches its spawn");
    meanwhile(go);
    answer.recv_timeout(NEVER).expect("the start is answered")
}

/// Asks the agents list and where a sign-in stands, each of which must be answered while the
/// caller's start still waits.
fn the_pages_are_answered<'scope>(
    scope: &'scope std::thread::Scope<'scope, '_>,
    caps: &'scope AgentCaps,
    env: &'scope [(&'static str, OsString)],
) {
    let (answered, pages) = mpsc::channel();
    scope.spawn(move || {
        let _scope = LayoutScope::enter(&layout_of(env));
        let listed = caps.list(PLUGIN, "p1".into(), 0).map(drop);
        let _ = answered.send(listed);
        let _ = answered.send(caps.sign_in_status(PLUGIN, "codex".into(), 3).map(drop));
    });
    for page in ["the agents list", "the sign-in's state"] {
        pages.recv_timeout(NEVER).expect(page).expect(page);
    }
}

fn shell_of(caps: &AgentCaps) -> Result<Answer, Refusal> {
    caps.terminal(Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    })
}

fn held_at_its_spawns() -> Case {
    let mut case = Case::new();
    case.caps.runs = Arc::new(Runs::contained(behind_a_door));
    case
}

#[test]
fn a_call_is_answered_while_a_shells_start_waits() {
    let case = held_at_its_spawns();
    let (caps, env) = (&case.caps, &case.env);
    std::thread::scope(|scope| {
        let shell = while_it_waits(
            scope,
            env,
            move || shell_of(caps),
            |go| {
                the_pages_are_answered(scope, caps, env);
                go.send(()).expect("the start still waits");
            },
        );
        assert!(matches!(shell, Ok(Answer::Opened(_))), "{shell:?}");
    });
    case.caps.close(true).expect("closed");
}

#[test]
fn a_shell_whose_host_stops_during_its_start_is_ended() {
    let case = held_at_its_spawns();
    let (caps, env) = (&case.caps, &case.env);
    std::thread::scope(|scope| {
        let (stopped, stop) = mpsc::channel();
        let shell = while_it_waits(
            scope,
            env,
            move || shell_of(caps),
            |go| {
                scope.spawn(move || {
                    let _scope = LayoutScope::enter(&layout_of(env));
                    stopped.send(caps.close(true))
                });
                go.send(()).expect("the start still waits");
            },
        );
        assert!(matches!(shell, Ok(Answer::Opened(_))), "{shell:?}");
        stop.recv_timeout(NEVER)
            .expect("the stop ends")
            .expect("closed");
    });
    let held = case.caps.held();
    assert!(held.shells.is_empty(), "no shell is kept");
}

/// A program that leaves its session and writes a rising count into `beat`.
const LEFT: &str = r#"use POSIX;
exit 0 if fork();
POSIX::setsid() > 0 or POSIX::_exit(1);
POSIX::_exit(0) if fork();
close STDIN; close STDOUT; close STDERR;
for (my $count = 1; ; $count++) {
    open(my $file, ">", "beat.part") or POSIX::_exit(1);
    print $file "$count\n"; close $file;
    rename "beat.part", "beat";
    select(undef, undef, undef, 0.05);
}
"#;

struct Removable(PathBuf, Arc<AtomicBool>);

impl Projects for Removable {
    fn root(&self, _: &str) -> Option<PathBuf> {
        (!self.removed("")).then(|| self.0.clone())
    }

    fn removed(&self, _: &str) -> bool {
        self.1.load(Ordering::SeqCst)
    }

    fn launch_paths(&self, _: &str) -> Result<LaunchPaths, Refusal> {
        Ok(LaunchPaths::default())
    }
}

#[test]
fn a_shell_that_comes_up_after_its_project_went_is_ended() {
    let mut case = held_at_its_spawns();
    let gone = Arc::new(AtomicBool::new(false));
    case.caps.projects = Box::new(Removable(case.project.clone(), Arc::clone(&gone)));
    let (caps, env) = (&case.caps, &case.env);
    std::thread::scope(|scope| {
        let shell = while_it_waits(
            scope,
            env,
            move || shell_of(caps),
            |go| {
                gone.store(true, Ordering::SeqCst);
                go.send(()).expect("the start still waits");
            },
        );
        let answer = format!("{shell:?}");
        assert!(answer.contains("agents_project_unknown"), "{answer}");
    });
    assert!(case.caps.held().shells.is_empty(), "no shell is kept");
    case.caps.close(true).expect("closed");
}

/// What a shell left running in a session of its own ends with its project, and writes nothing into
/// the folder after that.
#[test]
fn a_removed_project_ends_what_its_shell_left_behind() {
    let mut case = Case::new();
    let gone = Arc::new(AtomicBool::new(false));
    case.caps.projects = Box::new(Removable(case.project.clone(), Arc::clone(&gone)));
    std::fs::write(case.project.join("left.pl"), LEFT).expect("a script");
    let Ok(Answer::Opened(id)) = shell_of(&case.caps) else {
        panic!("no shell opens");
    };
    super::typed(&case, &id, "/usr/bin/perl left.pl\r");
    let beat = case.project.join("beat");
    let count = || std::fs::read_to_string(&beat).unwrap_or_default();
    let changes = |from: &str, within| poll_until(Instant::now() + within, || count() != from);
    assert!(changes("", NEVER), "nothing is left behind");
    let first = count();
    assert!(changes(&first, NEVER), "it does not write on");
    case.caps.enforce_access();
    assert_eq!(case.caps.running().expect("counted"), 1);
    gone.store(true, Ordering::SeqCst);
    case.caps.enforce_access();
    assert_eq!(case.caps.running().expect("counted"), 0);
    let last = count();
    assert!(!changes(&last, Duration::from_secs(1)), "it writes on");
}

#[test]
fn a_call_is_answered_while_a_sign_ins_program_starts() {
    let case = held_at_its_spawns();
    case.fake(
        "codex",
        "#!/bin/sh\nread -r initialize\necho '{\"id\":1,\"result\":{}}'\nread -r rest\n",
    );
    let (caps, env) = (&case.caps, &case.env);
    std::thread::scope(|scope| {
        let started = while_it_waits(
            scope,
            env,
            move || caps.sign_in(PLUGIN, "codex".into(), 3, true),
            |go| {
                the_pages_are_answered(scope, caps, env);
                go.send(()).expect("the start still waits");
            },
        );
        assert_eq!(started.expect("started").state, SignInState::Starting);
    });
    case.caps.close(true).expect("closed");
}
