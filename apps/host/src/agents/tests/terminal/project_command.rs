use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use kernel_processes::finding::Places;
use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use kernel_storage::fs_home::home;
use sdk::Refusal;
use sdk::generated::projects::{self, CommandMode, OverviewTabId};
use serde_json::{Value, json};

use super::super::{Case, Counted, layout_of};
use crate::agents::terminal::{Action, Answer, command_keys};
use crate::agents::{AgentCaps, Projects};
use crate::daemon::dispatch::{Dispatch, Phase};
use crate::gateway::bundled_grants;
use crate::layout::host_finding_seed;
use crate::poll_support::poll_until;
use crate::project_policy::LaunchPaths;
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;
use crate::workflow_host;

#[cfg(target_os = "macos")]
mod editor;

struct Saved(
    PathBuf,
    Arc<Mutex<AgentAccess>>,
    Arc<Mutex<Option<LaunchPaths>>>,
);

impl Projects for Saved {
    fn root(&self, _: &str) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn launch_paths(&self, _: &str) -> Result<LaunchPaths, Refusal> {
        let whole = self.2.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(paths) = &*whole {
            return Ok(paths.clone());
        }
        let access = *self.1.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(LaunchPaths::under(AgentPolicy {
            access,
            ..AgentPolicy::default()
        }))
    }
}

struct Fixture {
    case: Case,
    dispatch: Dispatch,
    caps: Arc<AgentCaps>,
    access: Arc<Mutex<AgentAccess>>,
    whole: Arc<Mutex<Option<LaunchPaths>>>,
    folder: PathBuf,
    project: String,
}

impl Fixture {
    fn new() -> Self {
        let case = Case::new();
        let state = case.state_root();
        let base = case.project.parent().expect("a base").to_path_buf();
        let folder = base.join("projects/alpha");
        fs::create_dir_all(&folder).expect("a project folder");
        let mut db = store::open(&state).expect("the store");
        let tx = db.transaction().expect("a write");
        home::set_home(&tx, &base.join("projects")).expect("a home");
        tx.commit().expect("committed");
        let access = Arc::new(Mutex::new(AgentAccess::Sandboxed));
        let whole = Arc::new(Mutex::new(None));
        let layout = layout_of(&case.env);
        let places = Places::new(
            vec!["/usr/bin".into(), "/bin".into()],
            None,
            host_finding_seed(&layout),
        );
        let caps = AgentCaps::new(
            layout,
            places,
            Box::new(Saved(
                folder.clone(),
                Arc::clone(&access),
                Arc::clone(&whole),
            )),
            Box::new(Counted::default()),
        );
        let caps = Arc::new(caps.expect("the provider"));
        let serving = Arc::new(Serving::new());
        let writer = store::open(&state).expect("the store");
        let switches = HostSwitches::load(&writer);
        let dispatch = Dispatch::new(state, bundled_grants(), switches, writer, serving)
            .with_agents(Arc::clone(&caps));
        assert!(caps.me.get().is_some(), "a start can go on behind its call");
        let mut fixture = Self {
            case,
            dispatch,
            caps,
            access,
            whole,
            folder,
            project: String::new(),
        };
        let adopted = fixture.dispatch.call(
            "projects-ui",
            Phase::Act,
            "projects.adopt",
            br#"{"folder":"alpha"}"#,
            None,
        );
        let adopted: Value = serde_json::from_slice(&adopted).expect("a reply");
        fixture.project = adopted["output"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{adopted}"))
            .to_owned();
        fixture
    }

    fn projects<T>(
        &self,
        capability: &'static sdk::Capability,
        request: impl FnOnce(&sdk_host::Bound<'_, '_>) -> Result<T, Refusal>,
    ) -> T {
        let mut db = store::open(&self.case.state_root()).expect("the store");
        let switches = HostSwitches::load(&db);
        let serving = Arc::new(Serving::new());
        workflow_host::write_as(
            "projects", &mut db, &switches, &serving, capability, request,
        )
        .expect("the projects call")
    }

    fn saved(&self, text: &str, version: u64) -> u64 {
        self.projects(&projects::OVERVIEW_SAVE, |host| {
            crazyagent_plugin_projects::overview_save(
                host,
                self.project.clone(),
                OverviewTabId::InstallAndUse,
                text.as_bytes().to_vec(),
                version,
            )
        })
    }

    fn asked(&self, action: Value) -> Value {
        serde_json::from_slice(&self.dispatch.terminal(action)).expect("a reply")
    }

    fn plan(&self, version: u64, line: u32) -> Value {
        self.asked(json!({
            "do": "command_plan", "project": self.project, "version": version, "line": line,
        }))
    }

    fn run(&self, version: u64, line: u32, digest: &Value) -> Value {
        self.ended(self.run_asked(version, line, digest))
    }

    fn run_asked(&self, version: u64, line: u32, digest: &Value) -> Value {
        self.asked(json!({
            "do": "command", "project": self.project, "version": version, "line": line,
            "digest": digest, "rows": 24, "cols": 80,
        }))
    }

    /// Asks again for as long as a reply says that its opening goes on.
    fn ended(&self, mut reply: Value) -> Value {
        let until = Instant::now() + Duration::from_secs(60);
        while let Some(id) = reply["opening"].as_str() {
            assert!(Instant::now() < until, "the opening never ended");
            reply = self.asked(json!({ "do": "opening", "id": id }));
        }
        reply
    }

    fn shells(&self) -> usize {
        self.caps.held().shells.len()
    }
}

fn block(line: &str) -> String {
    format!("```sh\n{line}\n```\n")
}

#[test]
fn the_confirmed_line_is_typed_into_a_new_shell_of_the_project_and_run() {
    let fixture = Fixture::new();
    let version = fixture.saved(&block("echo ra''n"), 0);
    let plan = fixture.plan(version, 0)["plan"].clone();
    assert_eq!(plan["line"], "echo ra''n", "{plan}");
    assert_eq!(plan["project"], "alpha");
    assert_eq!(plan["folder"], fixture.folder.display().to_string());
    assert_eq!(plan["access"], "sandboxed");
    assert_eq!(plan["network"], "open");
    assert_eq!(plan["mode"], "type_and_run");
    assert_eq!(fixture.shells(), 0, "a plan opens nothing");
    let input = json!({ "project": fixture.project }).to_string();
    let served = fixture.dispatch.call(
        "project-ui",
        Phase::Render,
        "project_policy.shell",
        input.as_bytes(),
        None,
    );
    let served: Value = serde_json::from_slice(&served).expect("a reply");
    let told = json!({
        "unserved": null,
        "hidden_shuts_folder": false,
        "git_reads_only": true,
        "editor_runs": cfg!(target_os = "macos"),
    });
    assert_eq!(served, json!({ "output": told }));
    let opened = fixture.run(version, 0, &plan["digest"]);
    let id = opened["terminal"].as_str().expect("a terminal").to_owned();
    assert_eq!(fixture.shells(), 1);
    shows(&fixture, &id, "\r\nran\r\n");
    fixture.caps.terminal(Action::Close { id }).expect("closed");
}

#[test]
fn a_command_that_waits_behind_another_change_is_told_that_it_opens() {
    let fixture = Fixture::new();
    let version = fixture.saved(&block("echo ra''n"), 0);
    let digest = fixture.plan(version, 0)["plan"]["digest"].clone();
    let (taken, is_taken) = std::sync::mpsc::channel();
    let (let_go, gone) = std::sync::mpsc::channel::<()>();
    let caps = Arc::clone(&fixture.caps);
    let change = std::thread::spawn(move || {
        let _turn = caps.held.alone();
        let _ = taken.send(());
        let _ = gone.recv_timeout(Duration::from_secs(10));
    });
    is_taken.recv().expect("the change began");
    let reply = fixture.run_asked(version, 0, &digest);
    assert!(reply["opening"].is_string(), "{reply}");
    let _ = let_go.send(());
    change.join().expect("the change ended");
    let opened = fixture.ended(reply);
    let id = opened["terminal"].as_str().expect("a terminal").to_owned();
    shows(&fixture, &id, "\r\nran\r\n");
    fixture.caps.terminal(Action::Close { id }).expect("closed");
}

/// What bash writes between a line and its answer as it takes no more pasted text.
const PASTE_OFF: &str = "\u{1b}[?2004l\r";

/// Reads a shell of the fixture until it shows a text. Output: all it showed, less [`PASTE_OFF`].
fn shows(fixture: &Fixture, id: &str, text: &str) -> String {
    let mut all = String::new();
    let reached = poll_until(Instant::now() + Duration::from_secs(60), || {
        let read = fixture.caps.terminal(Action::Read {
            id: id.to_owned(),
            from: 0,
        });
        let Ok(Answer::Output { data, .. }) = read else {
            panic!("{read:?}");
        };
        all = String::from_utf8_lossy(&data).replace(PASTE_OFF, "");
        all.contains(text)
    });
    assert!(reached, "no {text:?} in {all:?}");
    all
}

/// Opens a shell of the fixture, types a line, waits for a text and closes the shell.
/// Output: everything the shell showed.
#[cfg(target_os = "macos")]
fn told(fixture: &Fixture, line: &str, text: &str) -> String {
    let shell = Action::Shell {
        project: fixture.project.clone(),
        rows: 24,
        cols: 200,
    };
    let Ok(Answer::Opened(id)) = fixture.caps.terminal(shell) else {
        panic!("no shell");
    };
    let data_hex = format!("{line}\r")
        .bytes()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let typed = Action::Input {
        id: id.clone(),
        data_hex,
    };
    fixture.caps.terminal(typed).expect("typed");
    let all = shows(fixture, &id, text);
    fixture.caps.terminal(Action::Close { id }).expect("closed");
    all
}

#[cfg(target_os = "macos")]
#[test]
fn a_full_access_terminal_starts_with_nothing_a_sandboxed_one_left() {
    let fixture = Fixture::new();
    let plant = "for f in .cshrc .tcshrc .login .logout .kshrc .zshrc .profile .zsh_history; \
        do echo 'echo ran-planted' > ~/$f; done; mkdir -p ~/.nix-profile/bin; \
        cp /bin/echo ~/.nix-profile/bin/left; echo signed > ~/.token; echo set-$((1+1))";
    told(&fixture, plant, "set-2");
    let look = "ls -A ~ ~/.nix-profile/bin; cat ~/.zsh_history ~/.token; echo seen-$((1+1))";
    let again = told(&fixture, look, "seen-2");
    for gone in [".cshrc", ".tcshrc", ".login", ".logout", ".kshrc", ".zshrc"] {
        assert!(!again.contains(gone), "{gone} in {again}");
    }
    assert!(again.contains("signed"), "a tool's own file stays: {again}");
    *fixture.access.lock().expect("the access") = AgentAccess::Full;
    let full = told(&fixture, look, "seen-2");
    for gone in ["ran-planted", "signed", "left\r\n"] {
        assert!(!full.contains(gone), "{gone} in {full}");
    }
    told(
        &fixture,
        "echo full-sign-in > ~/.token; echo set-$((1+1))",
        "set-2",
    );
    *fixture.access.lock().expect("the access") = AgentAccess::OwnBranch;
    let back = told(&fixture, look, "seen-2");
    assert!(
        back.contains("signed") && !back.contains("full-sign-in"),
        "{back}"
    );
    *fixture.access.lock().expect("the access") = AgentAccess::Full;
    assert!(told(&fixture, look, "seen-2").contains("full-sign-in"));
}

#[test]
fn a_plan_names_the_access_its_terminal_runs_with() {
    let fixture = Fixture::new();
    let version = fixture.saved(&block("echo ran"), 0);
    for (saved, shown) in [
        (AgentAccess::Sandboxed, "sandboxed"),
        (AgentAccess::OwnBranch, "sandboxed"),
        (AgentAccess::Full, "full"),
    ] {
        *fixture.access.lock().expect("the access") = saved;
        let plan = fixture.plan(version, 0);
        assert_eq!(plan["plan"]["access"], shown, "{saved:?}");
    }
}

#[test]
fn a_tab_edited_after_the_plan_answers_terminal_command_changed_and_opens_no_shell() {
    let fixture = Fixture::new();
    let version = fixture.saved(&block("echo shown"), 0);
    let digest = fixture.plan(version, 0)["plan"]["digest"].clone();
    fixture.saved(&block("echo other"), version);
    assert_eq!(
        fixture.run(version, 0, &digest)["refused"],
        "terminal_command_changed"
    );
    assert_eq!(
        fixture.run(version + 1, 0, &digest)["refused"],
        "terminal_command_changed"
    );
    assert_eq!(fixture.shells(), 0);
}

#[test]
fn access_saved_after_the_plan_answers_terminal_command_changed() {
    let fixture = Fixture::new();
    let version = fixture.saved(&block("echo shown"), 0);
    let digest = fixture.plan(version, 0)["plan"]["digest"].clone();
    *fixture.access.lock().expect("the access") = AgentAccess::Full;
    assert_eq!(
        fixture.run(version, 0, &digest)["refused"],
        "terminal_command_changed"
    );
    assert_eq!(fixture.shells(), 0);
}

/// Every change of what the shell runs under that the sheet does not show by itself.
fn unseen_changes() -> Vec<(&'static str, LaunchPaths)> {
    let policy = AgentPolicy::default;
    let toolchain = serde_json::from_value(json!({
        "access": "sandboxed", "toolchains": [{ "toolchain": "rust", "allowed": true }],
    }));
    vec![
        (
            "read",
            LaunchPaths::under_folders(policy(), "/opt/read", ""),
        ),
        (
            "hidden",
            LaunchPaths::under_folders(policy(), "", "private"),
        ),
        (
            "toolchain",
            LaunchPaths::under(toolchain.expect("a policy")),
        ),
    ]
}

#[test]
fn any_choice_the_shell_runs_under_saved_after_the_plan_answers_terminal_command_changed() {
    let fixture = Fixture::new();
    let version = fixture.saved(&block("echo shown"), 0);
    let digest = fixture.plan(version, 0)["plan"]["digest"].clone();
    let (root, paths) = fixture.caps.shell_place(&fixture.project).expect("a place");
    for (what, changed) in unseen_changes() {
        *fixture.whole.lock().expect("the choices") = Some(changed);
        assert_ne!(fixture.plan(version, 0)["plan"]["digest"], digest, "{what}");
        let run = fixture.run(version, 0, &digest);
        assert_eq!(run["refused"], "terminal_command_changed", "{what}");
        let size = kernel_processes::exec::Size { rows: 24, cols: 80 };
        let late = fixture
            .caps
            .typed_shell(&fixture.project, &root, &paths, size, b"echo");
        let changed = "terminal_command_changed".to_owned();
        assert_eq!(late, Err(Refusal::Rejected { code: changed }), "{what}");
    }
    assert_eq!(fixture.shells(), 0);
    *fixture.whole.lock().expect("the choices") = None;
    assert_eq!(fixture.plan(version, 0)["plan"]["digest"], digest);
}

#[test]
fn a_command_that_cannot_be_typed_says_why_also_when_its_shell_is_gone() {
    let fixture = Fixture::new();
    let shell = Action::Shell {
        project: fixture.project.clone(),
        rows: 24,
        cols: 80,
    };
    let Ok(Answer::Opened(id)) = fixture.caps.terminal(shell) else {
        panic!("no shell");
    };
    let run = fixture.caps.held().shells[&id].run;
    let closed = fixture.caps.terminal(Action::Close { id: id.clone() });
    assert_eq!(closed, Ok(Answer::Done));
    let refused = fixture.caps.type_or_close(&id, run, b"echo");
    let Err(Refusal::Failed { code }) = refused else {
        panic!("{refused:?}");
    };
    assert!(code.starts_with("exec_"), "{code}");
}

#[test]
fn access_or_a_folder_saved_between_the_check_and_the_shell_opens_no_shell() {
    let fixture = Fixture::new();
    let (root, paths) = fixture.caps.shell_place(&fixture.project).expect("a place");
    let size = kernel_processes::exec::Size { rows: 24, cols: 80 };
    let typed = |folder: &Path| {
        let caps = &fixture.caps;
        caps.typed_shell(&fixture.project, folder, &paths, size, b"echo")
    };
    let changed = Err(sdk::Refusal::Rejected {
        code: "terminal_command_changed".to_owned(),
    });
    assert_eq!(typed(root.parent().expect("a folder above")), changed);
    *fixture.access.lock().expect("the access") = AgentAccess::Full;
    assert_eq!(typed(&root), changed);
    assert_eq!(fixture.shells(), 0);
}

#[test]
fn a_tab_file_that_came_with_the_project_is_never_read_or_typed() {
    let fixture = Fixture::new();
    let overview = fixture.folder.join(".crazyagent/overview");
    fs::create_dir_all(&overview).expect("a folder");
    fs::write(overview.join("install-and-use.md"), block("echo planted")).expect("a shipped tab");
    for version in [0, 1] {
        let plan = fixture.plan(version, 0);
        assert!(plan["plan"].is_null(), "{plan}");
        assert!(!plan.to_string().contains("planted"), "{plan}");
    }
    assert_eq!(fixture.plan(0, 0)["refused"], "terminal_command_unknown");
    assert_eq!(
        fixture.run(0, 0, &json!("0"))["refused"],
        "terminal_command_unknown"
    );
    assert_eq!(fixture.shells(), 0);
}

#[test]
fn a_line_with_a_hidden_character_is_neither_planned_nor_typed() {
    let fixture = Fixture::new();
    let mut version = 0;
    for line in [
        "echo a\u{200b}b",
        "echo a\u{202e}b",
        "echo a\u{1b}[2Jb",
        "echo a\rb",
        "echo a\tb",
    ] {
        version = fixture.saved(&block(line), version);
        let plan = fixture.plan(version, 0);
        assert_eq!(plan["refused"], "terminal_command_refused", "{line:?}");
        let run = fixture.run(version, 0, &json!("0"));
        assert_eq!(run["refused"], "terminal_command_refused", "{line:?}");
    }
    assert_eq!(fixture.shells(), 0);
}

#[test]
fn a_line_past_the_list_and_a_digest_of_another_line_are_refused() {
    let fixture = Fixture::new();
    let version = fixture.saved("```sh\necho one\necho two\n```\n", 0);
    assert_eq!(
        fixture.plan(version, 2)["refused"],
        "terminal_command_unknown"
    );
    let digest = fixture.plan(version, 0)["plan"]["digest"].clone();
    assert_eq!(
        fixture.run(version, 1, &digest)["refused"],
        "terminal_command_changed"
    );
    assert_eq!(fixture.shells(), 0);
}

#[test]
fn type_only_writes_no_enter() {
    assert_eq!(
        command_keys("make", CommandMode::TypeOnly),
        Some(b"make".to_vec())
    );
    assert_eq!(
        command_keys("make", CommandMode::TypeAndRun),
        Some(b"make\r".to_vec())
    );
    assert_eq!(command_keys("make", CommandMode::Off), None);
    let fixture = Fixture::new();
    let (root, paths) = fixture.caps.shell_place(&fixture.project).expect("a place");
    let keys = command_keys("echo ra''n", CommandMode::TypeOnly).expect("keys");
    let size = kernel_processes::exec::Size { rows: 24, cols: 80 };
    let id = fixture
        .caps
        .typed_shell(&fixture.project, &root, &paths, size, &keys)
        .expect("typed");
    shows(&fixture, &id, "echo ra''n");
    fixture
        .caps
        .terminal(Action::Input {
            id: id.clone(),
            data_hex: "207461696c0d".into(),
        })
        .expect("typed on");
    shows(&fixture, &id, "\r\nran tail\r\n");
    fixture.caps.terminal(Action::Close { id }).expect("closed");
}

#[test]
fn the_saved_choice_decides_what_run_does() {
    let fixture = Fixture::new();
    let version = fixture.saved(&block("make"), 0);
    let choose = |mode| {
        fixture.projects(&projects::SAVE_COMMAND_MODE, |host| {
            crazyagent_plugin_projects::save_command_mode(host, fixture.project.clone(), mode)
        });
    };
    choose(CommandMode::TypeOnly);
    assert_eq!(fixture.plan(version, 0)["plan"]["mode"], "type_only");
    choose(CommandMode::Off);
    assert_eq!(fixture.plan(version, 0)["refused"], "terminal_command_off");
    choose(CommandMode::TypeAndRun);
    assert_eq!(fixture.plan(version, 0)["plan"]["mode"], "type_and_run");
}
