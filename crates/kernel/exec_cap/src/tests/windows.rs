use super::*;
use crate::poll_support::poll_until;
use kernel_processes::exec::{End, Ending};
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::paths::canonical;
use kernel_sandbox::profile::ProjectSandbox;
use kernel_sandbox::settings::{LinuxStrict, LinuxSupervisor};
use kernel_sandbox::test_hooks::STAND_IN;
use std::time::{Duration, Instant};

/// The longest a row waits for one thing to show or to end.
const WAIT: Duration = Duration::from_secs(60);
const SIZE: Size = Size { rows: 25, cols: 80 };
const OWNER: Owner = Owner(1);

/// A project, an agent home and the boundary of the start helper beside this test program.
struct Boundary {
    _temp: tempfile::TempDir,
    project: PathBuf,
    installed: InstalledSandbox,
}

impl Boundary {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = canonical(temp.path()).unwrap();
        let agent = root.join("agent");
        let [project, home, tmp, profiles] = [
            root.join("project"),
            agent.join("home"),
            agent.join("tmp"),
            root.join("profiles"),
        ];
        for folder in [&project.join("context"), &home, &tmp, &profiles] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let none = SandboxNetwork::Only(Vec::new());
        let sandbox = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, none).unwrap();
        let profile = profiles.join("agent.sb");
        let calls = LinuxSupervisor::On;
        let installed = InstalledSandbox::install(sandbox, &profile, calls, LinuxStrict::Off)
            .expect("the start helper is copied beside this test program");
        Self {
            _temp: temp,
            project,
            installed,
        }
    }

    /// A launch of the system's `cmd` with these words, in a folder of the project.
    fn cmd(&self, words: &[&str], folder: &Path) -> ConfinedLaunch {
        let mut cmd = Command::new(std::env::var("ComSpec").unwrap());
        cmd.arg("/D").args(words).current_dir(folder);
        confined(&self.installed, &self.project, &cmd).unwrap()
    }

    fn shell(&self, runs: &Runs) -> RunId {
        let launch = self.cmd(&["/K", "prompt $G"], &self.project);
        start_terminal(runs, OWNER, launch, SIZE).unwrap()
    }
}

fn soon(holds: impl FnMut() -> bool) -> bool {
    poll_until(Instant::now() + WAIT, holds)
}

/// Waits until a run drew a word. Output: all it drew.
fn shows(runs: &Runs, run: RunId, word: &str) -> String {
    let mut drawn = String::new();
    let came = soon(|| {
        drawn = everything(runs, run).0;
        drawn.contains(word)
    });
    assert!(came, "{word} never came: {drawn:?}");
    drawn
}

/// What a run drew so far, and how it ended once all of it was read.
fn everything(runs: &Runs, run: RunId) -> (String, Option<Ending>) {
    let (mut all, mut from) = (Vec::new(), 0);
    loop {
        let read = runs.read(OWNER, run, from).unwrap();
        if read.data.is_empty() {
            return (String::from_utf8_lossy(&all).into_owned(), read.ending);
        }
        from = read.next;
        all.extend_from_slice(&read.data);
    }
}

fn ended(runs: &Runs, run: RunId) -> (String, Ending) {
    let mut last = (String::new(), None);
    let over = soon(|| {
        last = everything(runs, run);
        last.1.is_some()
    });
    assert!(over, "it never ended: {last:?}");
    (last.0, last.1.unwrap())
}

#[test]
fn a_terminal_run_echoes_and_its_stop_ends_every_child() {
    let boundary = Boundary::new();
    let inner = boundary.project.join("inner");
    std::fs::create_dir(&inner).unwrap();
    let runs = Runs::default();
    let run = boundary.shell(&runs);
    runs.write(OWNER, run, b"echo is-%TERM%\r").unwrap();
    shows(&runs, run, &format!("is-{TERMINAL_TYPE}"));
    runs.write(OWNER, run, b"cmd /D /K \"cd inner&set /a 40000+2\"\r")
        .unwrap();
    shows(&runs, run, "40002");
    assert!(std::fs::remove_dir(&inner).is_err(), "a child stands in it");
    assert_eq!(runs.end(OWNER, run), Ok(End::Open));
    assert_eq!(runs.kill(OWNER, run), Ok(End::Whole));
    assert!(soon(|| std::fs::remove_dir(&inner).is_ok()));
    assert_eq!(runs.stop(OWNER, run), Ok(()));
}

#[test]
fn a_new_size_reaches_the_program_on_the_terminal() {
    let boundary = Boundary::new();
    let runs = Runs::default();
    let run = boundary.shell(&runs);
    runs.write(OWNER, run, b"echo is-%TERM%\r").unwrap();
    shows(&runs, run, TERMINAL_TYPE);
    runs.resize(OWNER, run, 131, 113).unwrap();
    let told = (0..10).any(|_| {
        runs.write(OWNER, run, b"mode con\r").unwrap();
        poll_until(Instant::now() + Duration::from_secs(3), || {
            let drawn = everything(&runs, run).0;
            drawn.contains("113") && drawn.contains("131")
        })
    });
    assert!(told, "{:?}", everything(&runs, run).0);
    runs.stop(OWNER, run).unwrap();
}

#[test]
fn the_helpers_exit_codes_are_the_programs_unless_the_helper_says_why() {
    let boundary = Boundary::new();
    let runs = Runs::default();
    for code in [0, 9, 124, 125] {
        let words = ["/C", &format!("echo last-words& exit {code}")];
        let launch = boundary.cmd(&words, &boundary.project);
        let run = start_terminal(&runs, OWNER, launch, SIZE).unwrap();
        let (drawn, ending) = ended(&runs, run);
        assert_eq!(ending, Ending::Code(code), "{drawn:?}");
        assert!(drawn.contains("last-words"), "{drawn:?}");
        assert_eq!(runs.helper_reason(OWNER, run), Ok(None));
        runs.stop(OWNER, run).unwrap();
    }
    let launch = boundary.cmd(&["/C", "echo never"], &boundary.project);
    std::fs::remove_file(boundary.installed.profile()).unwrap();
    let run = start_terminal(&runs, OWNER, launch, SIZE).unwrap();
    let (drawn, ending) = ended(&runs, run);
    assert_eq!(ending, Ending::Helper(125), "{drawn:?}");
    assert_eq!(drawn, "", "the helper's words are no part of the screen");
    let reason = runs.helper_reason(OWNER, run).unwrap();
    assert!(reason.is_some_and(|said| !said.is_empty()));
}

#[test]
fn a_run_starts_in_its_working_folder_and_keeps_it_in_place_until_it_ended() {
    let boundary = Boundary::new();
    let (inner, moved) = (
        boundary.project.join("inner"),
        boundary.project.join("moved"),
    );
    std::fs::create_dir(&inner).unwrap();
    let launch = boundary.cmd(&["/C", "cd& set /p word="], &inner);
    assert!(std::fs::rename(&inner, &moved).is_err());
    let runs = Runs::default();
    let run = start(&runs, OWNER, launch).unwrap();
    assert!(std::fs::rename(&inner, &moved).is_err(), "it just started");
    shows(&runs, run, inner.to_str().unwrap());
    assert!(std::fs::rename(&inner, &moved).is_err(), "it runs");
    runs.write(OWNER, run, b"word\r\n").unwrap();
    let (said, ending) = ended(&runs, run);
    assert_eq!(ending, Ending::Code(0), "{said}");
    assert_eq!(said.trim(), inner.to_str().unwrap());
    assert!(soon(|| std::fs::rename(&inner, &moved).is_ok()));
    assert_eq!(std::fs::read_dir(&moved).unwrap().count(), 0);
    drop(boundary.cmd(&["/C", "cd"], &moved));
    std::fs::rename(&moved, &inner).unwrap();
}
