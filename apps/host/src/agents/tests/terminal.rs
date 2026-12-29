use std::path::PathBuf;
use std::time::{Duration, Instant};

use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use sdk::Refusal;
use sdk::generated::agents::Provide;

use super::usage::{account, counted, counts};
use super::{Case, PLUGIN};
use crate::agents::Projects;
use crate::agents::terminal::{Action, Answer, interactive, serve};
use crate::poll_support::poll_until;
use crate::project_policy::LaunchPaths;

/// A fake harness on a terminal: it shows its words, terminal type and home, then echoes one
/// typed line with the terminal's size.
const SCREEN: &str = r#"#!/bin/sh
test -t 0 && test -t 1 && echo "on a terminal"
echo "words $*"
echo "term $TERM"
ls -a "$CODEX_HOME$CLAUDE_CONFIG_DIR" | tr '\n' ' '
echo "ready"
read -r line
echo "got $line"
stty size
read -r line
"#;

fn refused(result: Result<Answer, Refusal>, expected: &str) {
    match result {
        Err(Refusal::Rejected { code } | Refusal::Failed { code }) => assert_eq!(code, expected),
        other => panic!("not refused with {expected}: {other:?}"),
    }
}

pub(super) fn opened(case: &Case, action: Action) -> String {
    match case.caps.terminal(action).expect("opened") {
        Answer::Opened(id) => id,
        other => panic!("{other:?}"),
    }
}

/// Reads a terminal until it shows a text. Output: all it showed.
fn shown(case: &Case, id: &str, text: &str) -> String {
    let mut all = String::new();
    let reached = poll_until(Instant::now() + Duration::from_secs(60), || {
        let read = case.caps.terminal(Action::Read {
            id: id.to_owned(),
            from: 0,
        });
        let Ok(Answer::Output { data, .. }) = read else {
            panic!("{read:?}");
        };
        all = String::from_utf8_lossy(&data).into_owned();
        all.contains(text)
    });
    assert!(reached, "no {text:?} in {all:?}");
    all
}

pub(super) fn typed(case: &Case, id: &str, text: &str) {
    let data_hex = text.bytes().map(|byte| format!("{byte:02x}")).collect();
    let answer = case.caps.terminal(Action::Input {
        id: id.to_owned(),
        data_hex,
    });
    assert_eq!(answer.expect("typed"), Answer::Done);
}

/// Opens a new session of a harness, types into it, resizes it and closes it. Output: what
/// its screen showed.
fn session(harness: &str, program: &str) -> String {
    let case = Case::new();
    case.fake(program, SCREEN);
    let id = opened(
        &case,
        Action::Session {
            project: "p1".into(),
            harness: harness.into(),
            rows: 24,
            cols: 80,
        },
    );
    let start = shown(&case, &id, "ready");
    assert!(start.contains("on a terminal"), "{start}");
    assert!(start.contains("term xterm-256color"), "{start}");
    refused(
        case.caps
            .output(PLUGIN, id.clone(), 0)
            .map(|_| Answer::Done),
        "agents_terminal_only",
    );
    refused(
        case.caps
            .send(PLUGIN, id.clone(), "hi".into())
            .map(|_| Answer::Done),
        "agents_terminal_only",
    );
    let resize = |rows, cols| {
        case.caps.terminal(Action::Resize {
            id: id.clone(),
            rows,
            cols,
        })
    };
    refused(resize(0, 80), "exec_size_invalid");
    resize(30, 100).expect("resized");
    let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
    assert!(
        listed
            .items
            .iter()
            .any(|agent| agent.id == id && agent.terminal)
    );
    typed(&case, &id, "hello\r");
    let all = shown(&case, &id, "30 100");
    assert!(all.contains("got hello"), "{all}");
    case.caps
        .terminal(Action::Close { id: id.clone() })
        .expect("closed");
    refused(
        case.caps.restart(PLUGIN, id.clone()).map(|_| Answer::Done),
        "agents_terminal_only",
    );
    refused(
        case.caps.terminal(Action::Read { id, from: 0 }),
        "terminal_unknown",
    );
    for home in case.agent_homes() {
        assert!(!home.join("auth.json").exists());
        assert!(!home.join(".credentials.json").exists());
    }
    all
}

#[test]
fn a_claude_session_runs_on_a_terminal_with_the_account_and_no_headless_words() {
    let all = session("claude-code", "claude");
    assert!(all.contains(".credentials.json"), "{all}");
    assert!(all.contains(".claude.json"), "{all}");
    assert!(all.contains("--permission-mode bypassPermissions"), "{all}");
    assert!(
        all.contains(r#""skipDangerousModePermissionPrompt":true"#),
        "{all}"
    );
    for headless in ["--print", "stream-json", "--no-session-persistence"] {
        assert!(!all.contains(headless), "{headless} in {all}");
    }
}

#[test]
fn a_codex_session_runs_on_a_terminal_with_the_account_and_no_app_server() {
    let all = session("codex", "codex");
    assert!(all.contains("auth.json"), "{all}");
    assert!(all.contains("danger-full-access"), "{all}");
    assert!(all.contains("check_for_update_on_startup=false"), "{all}");
    assert!(!all.contains("app-server"), "{all}");
}

#[test]
fn a_running_agent_gets_no_terminal_and_a_stopped_one_does() {
    let case = Case::new();
    case.fake(
        "claude",
        "#!/bin/sh\nif [ -t 0 ]; then echo screen; fi\nwhile read -r line; do :; done\n",
    );
    let agent = case
        .caps
        .start(PLUGIN, "p1".into(), "claude-code".into(), "t".into())
        .expect("started");
    let open = || Action::Agent {
        id: agent.id.clone(),
        rows: 24,
        cols: 80,
    };
    refused(case.caps.terminal(open()), "agents_already_running");
    refused(
        case.caps.terminal(Action::Read {
            id: agent.id.clone(),
            from: 0,
        }),
        "terminal_unknown",
    );
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let last = || {
        let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
        let found = listed.items.into_iter().find(|item| item.id == agent.id);
        let found = found.expect("the agent");
        (found.terminal, found.started_ms)
    };
    let after = |stamp: u64| {
        while crate::agents::now_ms() <= stamp {
            std::thread::yield_now();
        }
    };
    after(agent.started_ms);
    let id = opened(&case, open());
    assert_eq!(id, agent.id);
    shown(&case, &id, "screen");
    let on_screen = last();
    assert!(
        on_screen.0 && on_screen.1 > agent.started_ms,
        "{on_screen:?}"
    );
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    after(on_screen.1);
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("restarted");
    let headless = last();
    assert!(!headless.0 && headless.1 > on_screen.1, "{headless:?}");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
}

#[cfg(target_os = "macos")]
#[test]
fn a_project_shell_writes_the_project_and_not_the_host_state() {
    let case = Case::new();
    let id = opened(
        &case,
        Action::Shell {
            project: "p1".into(),
            rows: 24,
            cols: 80,
        },
    );
    let state = case.state_root();
    let line = format!(
        "echo made > made.txt; cat made.txt; ls '{}' || echo kept-$((1+1)); exit 3\r",
        state.join("agent-records").display()
    );
    typed(&case, &id, &line);
    let all = shown(&case, &id, "kept-2");
    assert!(all.contains("made"), "{all}");
    let mut code = None;
    assert!(poll_until(Instant::now() + Duration::from_secs(60), || {
        let read = case.caps.terminal(Action::Read {
            id: id.clone(),
            from: 0,
        });
        if let Ok(Answer::Output {
            ended: true,
            exit_code,
            ..
        }) = read
        {
            code = exit_code;
        }
        code.is_some()
    }));
    assert_eq!(code, Some(3));
    case.caps.terminal(Action::Close { id }).expect("closed");
}

#[cfg(target_os = "macos")]
#[test]
fn a_project_shell_cannot_read_a_hidden_folder_and_reaches_only_its_proxy() {
    let mut case = Case::new();
    let root = case.caps.projects.root("p1").expect("the project");
    std::fs::create_dir(root.join("private")).expect("a folder");
    std::fs::write(root.join("private/note"), "hidden-value").expect("a file");
    case.caps.projects = Box::new(Hiding(root));
    let shell = Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    };
    let id = opened(&case, shell);
    typed(
        &case,
        &id,
        "cat private/note; echo \"proxy=$HTTPS_PROXY\"; echo done-$((1+1))\r",
    );
    let all = shown(&case, &id, "done-2");
    assert!(!all.contains("hidden-value"), "{all}");
    assert!(all.contains("proxy=http://127.0.0.1:"), "{all}");
    case.caps.terminal(Action::Close { id }).expect("closed");
}

struct Unbounded(PathBuf);

impl Projects for Unbounded {
    fn root(&self, _: &str) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn launch_paths(&self, _: &str) -> Result<LaunchPaths, Refusal> {
        Ok(LaunchPaths::under(AgentPolicy {
            access: AgentAccess::Full,
            ..AgentPolicy::default()
        }))
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_full_access_shell_and_session_start_on_a_terminal_with_no_sandbox() {
    let mut case = Case::new();
    let root = case.caps.projects.root("p1").expect("the project");
    let outside = root.parent().expect("a folder").join("outside.txt");
    std::fs::write(&outside, "seen-outside").expect("a file");
    case.caps.projects = Box::new(Unbounded(root));
    let shell = Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    };
    let id = opened(&case, shell);
    let line = format!(
        "cat '{}'; echo \"proxy=$HTTPS_PROXY.\"; echo done-$((1+1))\r",
        outside.display()
    );
    typed(&case, &id, &line);
    let all = shown(&case, &id, "done-2");
    assert!(all.contains("seen-outside"), "{all}");
    assert!(all.contains("proxy=."), "{all}");
    case.caps.terminal(Action::Close { id }).expect("closed");
    case.fake("claude", SCREEN);
    let session = Action::Session {
        project: "p1".into(),
        harness: "claude-code".into(),
        rows: 24,
        cols: 80,
    };
    let id = opened(&case, session);
    let start = shown(&case, &id, "ready");
    assert!(start.contains("on a terminal"), "{start}");
    typed(&case, &id, "hello\r");
    shown(&case, &id, "got hello");
    case.caps.terminal(Action::Close { id }).expect("closed");
}

struct Hiding(PathBuf);

impl Projects for Hiding {
    fn root(&self, _: &str) -> Option<PathBuf> {
        Some(self.0.clone())
    }

    fn launch_paths(&self, _: &str) -> Result<LaunchPaths, Refusal> {
        let folder = self.0.join("private");
        Ok(LaunchPaths::hiding(folder.to_str().expect("a text path")))
    }
}

#[test]
fn a_terminal_request_that_is_not_one_is_refused_with_a_code() {
    let case = Case::new();
    let answer = |json: serde_json::Value| String::from_utf8(serve(Some(&case.caps), json));
    let cases = [
        (serde_json::json!({}), "terminal_action_invalid"),
        (
            serde_json::json!({"do": "read", "id": "x", "from": 0, "more": 1}),
            "terminal_action_invalid",
        ),
        (
            serde_json::json!({"do": "read", "id": "x", "from": 0}),
            "terminal_unknown",
        ),
        (
            serde_json::json!({"do": "input", "id": "x", "data_hex": "0g"}),
            "terminal_input_invalid",
        ),
        (
            serde_json::json!({"do": "input", "id": "x", "data_hex": ""}),
            "terminal_input_invalid",
        ),
        (
            serde_json::json!({"do": "close", "id": "x"}),
            "terminal_unknown",
        ),
    ];
    for (request, code) in cases {
        let expected = format!(r#"{{"refused":"{code}"}}"#);
        assert_eq!(answer(request).expect("text"), expected);
    }
    let words = |all: &[&str]| {
        all.iter()
            .map(|word| (*word).to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        interactive(
            false,
            &words(&["--print", "--input-format", "stream-json", "-x"])
        ),
        words(&["-x"])
    );
}

#[test]
fn an_open_shell_is_running_work_a_stop_needs_the_owners_word_for() {
    let case = Case::new();
    let shell = || Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    };
    let id = opened(&case, shell());
    assert_eq!(case.caps.running().expect("counted"), 1);
    case.caps.close(false).expect_err("a shell runs");
    assert_eq!(case.caps.running().expect("untouched"), 1);
    case.caps.close(true).expect("closed");
    assert_eq!(case.caps.running().expect("none"), 0);
    refused(
        case.caps.terminal(Action::Read { id, from: 0 }),
        "terminal_unknown",
    );
    refused(case.caps.terminal(shell()), "agents_host_stopping");
}

/// A fake Claude Code on a terminal that keeps transcripts: a message twice, a sub-agent's
/// message and a line written in two parts. A later launch in the same worktree writes the
/// first message again in another file, and one more.
const TRANSCRIBING: &str = r#"#!/bin/sh
dir="$CLAUDE_CONFIG_DIR/projects/-work"
mkdir -p "$dir/s1/subagents"
line() {
  printf '{"type":"assistant","sessionId":"s1","message":{"id":"%s","model":"claude-opus-5","usage":{"input_tokens":%s,"output_tokens":10}}}\n' "$1" "$2"
}
if [ -e ran ]; then
  { line m1 100; line m4 7; } > "$dir/s2.jsonl"
  echo "ready"
else
  : > ran
  { line m1 100; line m1 100; } > "$dir/s1.jsonl"
  line m2 20 > "$dir/s1/subagents/agent-a.jsonl"
  line m3 5 > part
  head -c 40 part >> "$dir/s1.jsonl"
  echo "ready"
  read -r go
  tail -c +41 part >> "$dir/s1.jsonl"
fi
while read -r line; do :; done
"#;

#[test]
fn a_claude_terminal_counts_its_transcripts_once_also_when_opened_again() {
    let mut case = Case::new();
    case.fake("claude", TRANSCRIBING);
    account(&case);
    let id = opened(
        &case,
        Action::Session {
            project: "p1".into(),
            harness: "claude-code".into(),
            rows: 24,
            cols: 80,
        },
    );
    shown(&case, &id, "ready");
    counts(&case, [120, 20]);
    typed(&case, &id, "go\r");
    counts(&case, [125, 30]);
    let next = case.restarted();
    drop(std::mem::replace(&mut case.caps, next));
    assert_eq!(counted(&case)[..2], [125, 30], "stopping counted again");
    let id = opened(
        &case,
        Action::Agent {
            id,
            rows: 24,
            cols: 80,
        },
    );
    shown(&case, &id, "ready");
    let cost = counts(&case, [132, 40]);
    assert!(cost > 0);
    case.caps.stop(PLUGIN, id).expect("stopped");
    assert_eq!(counts(&case, [132, 40]), cost);
}
