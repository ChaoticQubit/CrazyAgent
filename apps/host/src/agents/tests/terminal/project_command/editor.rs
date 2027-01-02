//! Commands and terminals that a project's editor shows, over the real shells of the host.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use kernel_sandbox::policy::{AgentAccess, AgentNetwork, AgentPolicy, IdeAgentFiles};
use sdk::generated::projects::{self, CommandMode};
use serde_json::{Value, json};

use super::{Fixture, block, shows};
use crate::agents::project_move::Terminals;
use crate::agents::terminal::{Action, Answer};
use crate::editor::bridge::tests::{ask, session};
use crate::editor::bridge::{Bridge, CAPABILITY_VARIABLE, SOCKET_VARIABLE};
use crate::poll_support::poll_until;
use crate::project_policy::LaunchPaths;

mod detached;

const WAIT: Duration = Duration::from_secs(60);

/// A project's bridge as its running editor holds it, with the extension's session.
struct Shown {
    fixture: Fixture,
    bridge: Bridge,
    session: Vec<u8>,
    _held: tempfile::TempDir,
}

/// A project at a level with the bridge its running editor holds, and the folder it is in.
fn bridged(access: AgentAccess) -> (Fixture, Bridge, tempfile::TempDir) {
    let fixture = Fixture::new();
    fixture.set(access);
    let held = tempfile::Builder::new()
        .prefix("ca-et-")
        .tempdir_in("/tmp")
        .expect("a folder");
    let top = std::fs::canonicalize(held.path()).expect("a real folder");
    let caps = fixture.caps.clone();
    let bridge = Bridge::open(&top, &top, &fixture.project, &fixture.folder, caps);
    (fixture, bridge.expect("a bridge"), held)
}

impl Shown {
    fn at(access: AgentAccess) -> Self {
        let (fixture, bridge, held) = bridged(access);
        let session = session(&bridge);
        Self {
            fixture,
            bridge,
            session,
            _held: held,
        }
    }

    fn ask(&self, name: &str, args: Value) -> Value {
        ask(&self.bridge, &self.session, name, args)
    }

    fn open(&self, level: &str) -> Value {
        self.ask(
            "ide.terminal_open",
            json!({ "level": level, "rows": 24, "cols": 200 }),
        )
    }

    fn opened(&self, level: &str) -> String {
        let reply = self.open(level);
        let id = reply["data"]["terminal"].as_str();
        id.unwrap_or_else(|| panic!("{reply}")).to_owned()
    }

    /// Types a line into a terminal and reads it as the extension does until a text shows.
    fn told(&self, id: &str, line: &str, text: &str) -> String {
        let data_hex: String = format!("{line}\r")
            .bytes()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let typed = self.ask(
            "ide.terminal_input",
            json!({ "terminal": id, "data_hex": data_hex }),
        );
        assert_eq!(typed["kind"], "ok", "{typed}");
        self.read(id, text)
    }

    fn read(&self, id: &str, text: &str) -> String {
        let (mut all, mut from) = (Vec::new(), 0);
        let reached = poll_until(Instant::now() + WAIT, || {
            let read = self.ask("ide.terminal_read", json!({ "terminal": id, "from": from }));
            let data = &read["data"];
            from = data["next"].as_u64().unwrap_or_else(|| panic!("{read}"));
            let hex = data["data_hex"].as_str().expect("bytes");
            all.extend(
                (0..hex.len() / 2)
                    .map(|at| u8::from_str_radix(&hex[2 * at..2 * at + 2], 16).expect("a byte")),
            );
            String::from_utf8_lossy(&all).contains(text)
        });
        let all = String::from_utf8_lossy(&all).into_owned();
        assert!(reached, "no {text:?} in {all:?}");
        all
    }

    fn confirmed(&self) -> LaunchPaths {
        self.fixture.confirmed()
    }
}

fn refused(code: &str) -> Value {
    json!({ "kind": "rejected", "code": code })
}

impl Fixture {
    fn confirmed(&self) -> LaunchPaths {
        let (_, paths) = self.caps.shell_place(&self.project).expect("a place");
        let level = paths.policy().access;
        paths.in_editor(level).expect("the project's own level")
    }

    fn set(&self, access: AgentAccess) {
        *self.access.lock().expect("the access") = access;
    }

    fn editor(&self, action: Value) -> Value {
        serde_json::from_slice(&self.dispatch.editor(action)).expect("a reply")
    }

    fn editor_run(&self, name: &str, version: u64, line: u32) -> Value {
        let mut action = json!({
            "do": name, "project": self.project, "version": version, "line": line,
        });
        if name == "run" {
            action["digest"] = json!("0");
        }
        self.editor(action)
    }
}

#[test]
fn a_command_with_a_semicolon_or_a_line_break_is_refused() {
    let fixture = Fixture::new();
    let mut version = 0;
    for text in [
        block("echo a; touch b"),
        block("echo a\rtouch b"),
        block("echo a \\\ntouch b"),
        block("echo a && touch b"),
    ] {
        version = fixture.saved(&text, version);
        for name in ["run_plan", "run"] {
            let reply = fixture.editor_run(name, version, 0);
            assert_eq!(reply["refused"], "terminal_command_refused", "{text:?}");
        }
    }
    for text in ["echo a; touch b", "echo a\ntouch b", "echo a"] {
        for name in ["run_plan", "run"] {
            let action = json!({
                "do": name, "project": fixture.project, "version": version, "line": 0,
                "digest": "0", "command": text,
            });
            assert_eq!(fixture.editor(action)["refused"], "editor_action_invalid");
        }
    }
    assert_eq!(fixture.shells(), 0);
}

#[test]
fn a_plan_for_the_editor_names_the_network_its_terminal_has_and_is_no_plan_for_the_tab() {
    let fixture = Fixture::new();
    let version = fixture.saved(&block("echo ran"), 0);
    for (level, access, network) in [
        (AgentAccess::Sandboxed, "sandboxed", "none"),
        (AgentAccess::OwnBranch, "own_branch", "open"),
        (AgentAccess::Full, "full", "open"),
    ] {
        fixture.set(level);
        let plan = fixture.editor_run("run_plan", version, 0)["plan"].clone();
        assert_eq!(plan["line"], "echo ran", "{plan}");
        assert_eq!(
            (&plan["access"], &plan["network"]),
            (&json!(access), &json!(network))
        );
        let tab = fixture.run(version, 0, &plan["digest"]);
        assert_eq!(tab["refused"], "terminal_command_changed");
    }
    let plan = fixture.editor_run("run_plan", version, 0)["plan"].clone();
    let run = json!({
        "do": "run", "project": fixture.project, "version": version, "line": 0,
        "digest": plan["digest"],
    });
    assert_eq!(fixture.editor(run)["refused"], "editor_not_open");
    assert_eq!(fixture.shells(), 0);
}

#[test]
fn the_saved_choice_decides_what_run_in_the_editor_does() {
    let fixture = Fixture::new();
    let version = fixture.saved(&block("make"), 0);
    let choose = |mode| {
        fixture.projects(&projects::SAVE_COMMAND_MODE, |host| {
            crazyagent_plugin_projects::save_command_mode(host, fixture.project.clone(), mode)
        });
    };
    let planned = || fixture.editor_run("run_plan", version, 0);
    choose(CommandMode::TypeOnly);
    assert_eq!(planned()["plan"]["mode"], "type_only");
    choose(CommandMode::Off);
    for name in ["run_plan", "run"] {
        let reply = fixture.editor_run(name, version, 0);
        assert_eq!(reply["refused"], "terminal_command_off", "{name}");
    }
    choose(CommandMode::TypeAndRun);
    assert_eq!(planned()["plan"]["mode"], "type_and_run");
    assert_eq!(fixture.shells(), 0);
}

#[test]
fn a_confirmed_command_is_typed_once_its_terminal_is_shown_and_not_before() {
    let shown = Shown::at(AgentAccess::Sandboxed);
    let served = shown.bridge.served();
    let confirmed = shown.confirmed();
    let run = thread::spawn(move || served.run(&confirmed, b"echo ra''n\r"));
    let given = shown.ask("ide.next", json!({}))["data"].clone();
    assert_eq!(given["kind"], "terminal", "{given}");
    assert!(!given.to_string().contains("echo"), "{given}");
    let id = given["terminal"].as_str().expect("a terminal").to_owned();
    let data = |from: u64| shown.ask("ide.terminal_read", json!({ "terminal": id, "from": from }));
    assert!(
        !data(0).to_string().contains("6563686f"),
        "typed before it was shown"
    );
    let answer = json!({ "ask": given["ask"], "done": true });
    assert_eq!(shown.ask("ide.answered", answer.clone())["kind"], "ok");
    shown.read(&id, "\r\nran\r\n");
    assert_eq!(run.join().expect("a run"), Ok(id));
    assert_eq!(
        shown.ask("ide.answered", answer),
        refused("ide_ask_unknown")
    );
}

#[test]
fn a_command_whose_terminal_is_not_shown_is_never_typed_and_leaves_no_shell() {
    let shown = Shown::at(AgentAccess::Sandboxed);
    let run = |shown: &Shown| {
        let (served, confirmed) = (shown.bridge.served(), shown.confirmed());
        thread::spawn(move || served.run(&confirmed, b"echo ran\r"))
    };
    let declined = run(&shown);
    let given = shown.ask("ide.next", json!({}))["data"].clone();
    shown.ask(
        "ide.answered",
        json!({ "ask": given["ask"], "done": false }),
    );
    assert_eq!(
        declined.join().expect("a run"),
        Err("editor_not_shown".to_owned())
    );
    assert_eq!(shown.fixture.shells(), 0);
    let unheard = run(&shown).join().expect("a run");
    assert_eq!(unheard, Err("editor_not_listening".to_owned()));
    assert_eq!(shown.fixture.shells(), 0);
}

#[test]
fn the_extension_can_start_no_command_of_the_project() {
    let shown = Shown::at(AgentAccess::Full);
    let version = shown.fixture.saved(&block("echo ran"), 0);
    for name in [
        "ide.run",
        "ide.run_plan",
        "ide.reveal",
        "ide.terminal_run",
        "ide.terminal_",
    ] {
        let args = json!({ "version": version, "line": 0 });
        assert_eq!(
            shown.ask(name, args),
            refused("ide_request_invalid"),
            "{name}"
        );
    }
    assert_eq!(shown.fixture.shells(), 0);
}

#[test]
fn a_terminal_above_the_projects_level_is_refused_by_the_host() {
    let shown = Shown::at(AgentAccess::Sandboxed);
    for (saved, above) in [
        (AgentAccess::Sandboxed, &["own_branch", "full"][..]),
        (AgentAccess::OwnBranch, &["full"][..]),
    ] {
        shown.fixture.set(saved);
        for level in above {
            assert_eq!(
                shown.open(level),
                refused("terminal_level_above"),
                "{saved:?} {level}"
            );
        }
    }
    assert_eq!(shown.open("owner"), refused("ide_request_invalid"));
    assert_eq!(shown.fixture.shells(), 0);
}

#[test]
fn a_terminal_at_each_level_reaches_what_its_level_allows_and_no_more() {
    let shown = Shown::at(AgentAccess::Full);
    let outside = shown
        .fixture
        .folder
        .parent()
        .expect("a parent")
        .join("outside");
    let look = format!(
        "echo in > inside; (echo out > {}) 2>/dev/null && echo wrote-$((1+1)) || echo kept-$((1+1)); env | grep -c CRAZYAGENT_; echo proxy-${{https_proxy:+set}}-end",
        outside.display()
    );
    for (level, wrote, proxy) in [
        ("sandboxed", "kept-2", "proxy--end"),
        ("own_branch", "kept-2", "proxy-set-end"),
        ("full", "wrote-2", "proxy--end"),
    ] {
        let id = shown.opened(level);
        let all = shown.told(&id, &look, &format!("\r\n{proxy}"));
        assert!(
            all.contains(&format!("\r\n{wrote}\r\n0\r\n")),
            "{level}: {all}"
        );
        shown.ask("ide.terminal_close", json!({ "terminal": id }));
    }
    assert_eq!(shown.fixture.shells(), 0);
}

#[test]
fn a_window_that_starts_again_ends_the_terminals_of_the_one_before_and_no_other() {
    let shown = Shown::at(AgentAccess::Sandboxed);
    let Ok(Answer::Opened(_)) = shown.fixture.caps.terminal(Action::Shell {
        project: shown.fixture.project.clone(),
        rows: 24,
        cols: 80,
    }) else {
        panic!("no shell");
    };
    let before = [shown.opened("sandboxed"), shown.opened("sandboxed")];
    assert_eq!(shown.fixture.shells(), 3);
    let ended = shown.ask("ide.terminal_close_all", json!({}));
    assert_eq!(ended, json!({ "kind": "ok", "data": null }));
    assert_eq!(shown.fixture.shells(), 1, "the app's own goes on");
    for id in before {
        let read = shown.ask("ide.terminal_read", json!({ "terminal": id, "from": 0 }));
        assert_eq!(read, refused("ide_terminal_unknown"));
    }
    shown.opened("sandboxed");
    let named = shown.ask("ide.terminal_close_all", json!({ "terminal": "x" }));
    assert_eq!(named, refused("ide_request_invalid"));
    assert_eq!(shown.fixture.shells(), 2);
}

#[test]
fn only_the_terminals_this_editor_opened_are_reached_through_it() {
    let shown = Shown::at(AgentAccess::Sandboxed);
    let own = shown.opened("sandboxed");
    let Ok(Answer::Opened(owners)) = shown.fixture.caps.terminal(Action::Shell {
        project: shown.fixture.project.clone(),
        rows: 24,
        cols: 80,
    }) else {
        panic!("no shell");
    };
    for (name, args) in [
        ("read", json!({ "terminal": owners, "from": 0 })),
        ("input", json!({ "terminal": owners, "data_hex": "0d" })),
        (
            "resize",
            json!({ "terminal": owners, "rows": 9, "cols": 9 }),
        ),
        ("close", json!({ "terminal": owners })),
    ] {
        let name = format!("ide.terminal_{name}");
        assert_eq!(
            shown.ask(&name, args),
            refused("ide_terminal_unknown"),
            "{name}"
        );
    }
    assert_eq!(
        shown.fixture.caps.terminal(Action::Shells {}),
        Ok(Answer::Shells(vec![(
            owners.clone(),
            shown.fixture.project.clone()
        )])),
        "the app shows its own terminals and not the editor's"
    );
    assert_eq!(
        shown
            .fixture
            .caps
            .terminals_left(Some(&shown.fixture.project)),
        Some(Terminals::Open)
    );
    let Shown {
        fixture, bridge, ..
    } = shown;
    drop(bridge);
    assert_eq!(
        fixture.shells(),
        1,
        "the editor's terminal {own} ends with it"
    );
    shows(&fixture, &owners, "");
}

#[test]
fn an_editors_terminal_ends_when_the_projects_access_is_narrowed() {
    let shown = Shown::at(AgentAccess::Full);
    let wide = shown.opened("full");
    let narrow = shown.opened("sandboxed");
    shown.fixture.set(AgentAccess::Sandboxed);
    shown.fixture.caps.enforce_access();
    let read = |id: &str| shown.ask("ide.terminal_read", json!({ "terminal": id, "from": 0 }));
    assert_eq!(read(&wide), refused("terminal_unknown"));
    assert_eq!(read(&narrow)["kind"], "ok");
}

#[test]
fn a_terminal_nobody_reads_is_ended_after_its_lease() {
    let shown = Shown::at(AgentAccess::Sandboxed);
    let id = shown.opened("sandboxed");
    let served = shown.bridge.served();
    served.sweep(Instant::now() + Duration::from_secs(29));
    assert_eq!(shown.fixture.shells(), 1);
    served.sweep(Instant::now() + Duration::from_secs(31));
    assert_eq!(shown.fixture.shells(), 0);
    let read = shown.ask("ide.terminal_read", json!({ "terminal": id, "from": 0 }));
    assert_eq!(read, refused("ide_terminal_unknown"));
}

#[test]
fn a_sandboxed_editor_terminal_has_no_network_and_keeps_the_choice_about_agents_files() {
    let policy = AgentPolicy {
        access: AgentAccess::OwnBranch,
        ide_agent_files: IdeAgentFiles::ReadOnly,
        ..AgentPolicy::default()
    };
    let at = |level| LaunchPaths::under(policy.clone()).in_editor(level);
    let sandboxed = at(AgentAccess::Sandboxed).expect("a lower level");
    assert_eq!(sandboxed.policy().network, AgentNetwork::None);
    let own = at(AgentAccess::OwnBranch).expect("the same level");
    assert_eq!(own.policy().network, policy.network);
    assert_eq!(own.agent_files().choice, IdeAgentFiles::ReadOnly);
    let tab = LaunchPaths::under(policy.clone()).agent_files();
    assert_eq!(tab.choice, IdeAgentFiles::AllowAll);
    assert_eq!(at(AgentAccess::Full), None);
}

#[test]
fn a_long_output_comes_in_parts_that_fit_a_reply() {
    let shown = Shown::at(AgentAccess::Sandboxed);
    let id = shown.opened("sandboxed");
    let all = shown.told(
        &id,
        "/usr/bin/perl -e 'print \"Z\" x 60000, \"end\", 1 + 1'",
        "Zend2",
    );
    assert!(all.contains(&"Z".repeat(60_000)));
}

/// The shipped extension in a stand-in for the editor's own interface: it opens a terminal, types
/// there, says when it saw the answer, and then waits for the owner's command to show.
const EXTENSION: &str = r#"
const { editor, load } = await import(process.argv[1]);
const stand = editor();
load(stand).activate({ subscriptions: [], secrets: { get: async () => undefined, store: async () => {} } });
const shows = (at, text) => new Promise((seen) => {
  const look = setInterval(() => {
    if (!stand.terminals[at]?.text().includes(text)) return;
    clearInterval(look);
    seen();
  }, 10);
});
await stand.commands.get("crazyagent.terminal.sandboxed")();
stand.terminals[0].pty.handleInput("echo typed-$((1+1))\r");
await shows(0, "typed-2");
console.log("ready");
await shows(1, "ran-2");
console.log(stand.terminals[1].name);
process.exit(0);
"#;

#[test]
fn the_shipped_extension_shows_and_types_in_the_hosts_real_shells() {
    let (fixture, bridge, _held) = bridged(AgentAccess::Sandboxed);
    let stand_in = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ide-extension/test/vscode.mjs");
    let mut node = Command::new("node")
        .args(["--input-type=module", "-e", EXTENSION])
        .arg(stand_in)
        .env(SOCKET_VARIABLE, bridge.socket())
        .env(CAPABILITY_VARIABLE, bridge.capability())
        .stdout(Stdio::piped())
        .spawn()
        .expect("node");
    let mut said = BufReader::new(node.stdout.take().expect("its output")).lines();
    let mut line = || said.next().expect("a line").expect("text");
    assert_eq!(line(), "ready");
    let id = bridge
        .served()
        .run(&fixture.confirmed(), b"echo ran-$((1+1))\r");
    assert!(id.is_ok(), "{id:?}");
    assert_eq!(line(), "Project command");
    assert!(node.wait().expect("an end").success());
}
