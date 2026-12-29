use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide};

use super::usage::{account, counted, counts};
use super::{Case, PLUGIN, git, signed_in_as};
use crate::agents::terminal::{Action, Answer, interactive, serve};
use crate::agents::{Accounts, Picked, Projects};
use crate::poll_support::poll_until;
use crate::project_policy::LaunchPaths;
use crate::store;
use crazyagent_plugin_harnesses::launch::Account;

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
    session_in(&Case::new(), harness, program)
}

fn session_in(case: &Case, harness: &str, program: &str) -> String {
    case.fake(program, SCREEN);
    let id = opened(
        case,
        Action::Session {
            project: "p1".into(),
            harness: harness.into(),
            rows: 24,
            cols: 80,
        },
    );
    let start = shown(case, &id, "ready");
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
    typed(case, &id, "hello\r");
    let all = shown(case, &id, "30 100");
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
    let trusted = all.contains(r#"={trust_level="trusted"}}"#);
    assert_eq!(trusted, cfg!(target_os = "macos"), "{all}");
    assert_eq!(all.contains("untrusted"), !trusted, "{all}");
}

#[test]
fn a_codex_session_in_a_project_with_codex_settings_trusts_nothing() {
    let case = Case::new();
    fs::create_dir(case.project.join(".codex")).expect("settings");
    let all = session_in(&case, "codex", "codex");
    assert!(all.contains(r#"={trust_level="untrusted"}"#), "{all}");
    assert!(!all.contains(r#"trust_level="trusted""#), "{all}");
}

/// A fake harness that says whether it can make `.codex` in its folder.
#[cfg(target_os = "macos")]
const SETTINGS_WRITER: &str = "#!/bin/sh\n\
    mkdir .codex 2>/dev/null && echo settings-made || echo settings-refused\n\
    read -r line\n";

#[cfg(target_os = "macos")]
#[test]
fn only_a_trusted_codex_launch_is_kept_from_the_settings_folder() {
    for (harness, program, expected) in [
        ("codex", "codex", "settings-refused"),
        ("claude-code", "claude", "settings-made"),
    ] {
        let case = Case::new();
        case.fake(program, SETTINGS_WRITER);
        let id = opened(
            &case,
            Action::Session {
                project: "p1".into(),
                harness: harness.into(),
                rows: 24,
                cols: 80,
            },
        );
        shown(&case, &id, expected);
        case.caps.terminal(Action::Close { id }).expect("closed");
    }
}

/// A fake Codex that changes a file and runs the git an agent in a linked copy may.
#[cfg(target_os = "macos")]
const CHANGER: &str = "#!/bin/sh\n\
    cat sub/.codex/kept >/dev/null 2>&1 && echo seen || echo unread\n\
    echo changed > kept.txt\n\
    git status --short\n\
    git add -A\n\
    git checkout -q HEAD -- . ':!kept.txt'\n\
    echo done-changing\n\
    read -r line\n";

#[cfg(target_os = "macos")]
#[test]
fn a_tracked_settings_folder_deeper_down_survives_the_agents_git_and_accept() {
    let case = Case::new();
    let kept = case.project.join("sub/.codex/kept");
    fs::create_dir_all(kept.parent().expect("a folder")).expect("settings");
    fs::write(&kept, "tracked\n").expect("a file");
    git(&case.project, &["add", "-A"]);
    git(&case.project, &["commit", "-qm", "settings"]);
    case.fake("codex", CHANGER);
    let id = opened(
        &case,
        Action::Session {
            project: "p1".into(),
            harness: "codex".into(),
            rows: 24,
            cols: 80,
        },
    );
    assert!(shown(&case, &id, "done-changing").contains("unread"));
    case.caps
        .terminal(Action::Close { id: id.clone() })
        .expect("closed");
    let tree = case.caps.diff(PLUGIN, id.clone(), 0).expect("a diff").tree;
    case.caps
        .accept(PLUGIN, id, tree, "the agent's work".into())
        .expect("accepted");
    assert_eq!(fs::read_to_string(&kept).expect("kept"), "tracked\n");
    assert_eq!(
        fs::read_to_string(case.project.join("kept.txt")).expect("landed"),
        "changed\n"
    );
    assert_eq!(git(&case.project, &["ls-files", "sub"]), "sub/.codex/kept");
    assert_eq!(git(&case.project, &["status", "--porcelain"]), "");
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
    case.fake("codex", SCREEN);
    let session = Action::Session {
        project: "p1".into(),
        harness: "codex".into(),
        rows: 24,
        cols: 80,
    };
    let id = opened(&case, session);
    let start = shown(&case, &id, "ready");
    assert!(start.contains(r#"={trust_level="untrusted"}"#), "{start}");
    assert!(!start.contains(r#"trust_level="trusted""#), "{start}");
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
            &words(&["--print", "--input-format", "stream-json", "-x"]),
            false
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
    second_account(&mut case, "claude-code");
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

struct Second;

impl Accounts for Second {
    fn pick(&self, _: &str, _: &str, _: &str) -> Result<Picked, &'static str> {
        Ok(Picked {
            key: None,
            id: 8,
            account: Account::Subscription,
            model: None,
        })
    }

    fn release(&self, _: u64) {}

    fn subscription(&self, _: &str, _: u64) -> Result<(), &'static str> {
        Ok(())
    }

    fn record_sign_in(&self, _: u64, _: bool) {}
}

/// Has every later start run under account 8, signed in and known to the usage store.
fn second_account(case: &mut Case, harness: &str) {
    signed_in_as(&case.state_root(), harness, 8, u64::MAX / 2);
    store::open(&case.state_root())
        .expect("the store")
        .execute_batch(
            "INSERT INTO model_accounts(seq,provider,method,name,model,keyed,signed_in)
               VALUES (8,'claude','subscription','Home','native-default',0,1)",
        )
        .expect("a second account");
    case.caps.accounts = Arc::new(Second);
}

/// A fake Claude Code that keeps a conversation: it says whether it found one, its words,
/// and leaves beside it everything that must not be kept.
const REMEMBERING: &str = r#"#!/bin/sh
dir="$CLAUDE_CONFIG_DIR/projects/-work"
if [ -f "$dir/s1.jsonl" ]; then
  echo "found $(cat "$dir/s1.jsonl")"
else
  mkdir -p "$dir/s1/subagents" "$dir/s1/tool-results" "$dir/memory"
  echo '{"type":"assistant","said":"MARKER"}' > "$dir/s1.jsonl"
  printf '{"type":"user","half' >> "$dir/s1.jsonl"
  echo '{"type":"assistant"}' > "$dir/s1/subagents/agent-a.jsonl"
  echo note > "$dir/memory/MEMORY.md"
  echo out > "$dir/s1/tool-results/a.txt"
  echo '{}' > "$CLAUDE_CONFIG_DIR/settings.json"
  if [ -e big ]; then head -c 34000000 /dev/zero > "$dir/big.jsonl"; fi
  echo fresh
fi
echo "words $*"
echo ready
while read -r line; do :; done
"#;

fn session_of(case: &Case, harness: &str) -> String {
    opened(
        case,
        Action::Session {
            project: "p1".into(),
            harness: harness.into(),
            rows: 24,
            cols: 80,
        },
    )
}

fn again(case: &Case, id: &str) -> String {
    let id = opened(
        case,
        Action::Agent {
            id: id.to_owned(),
            rows: 24,
            cols: 80,
        },
    );
    shown(case, &id, "ready")
}

fn kept_folder(case: &Case, id: &str) -> PathBuf {
    case.state_root().join("agent-conversations").join(id)
}

fn note(case: &Case, id: &str) -> Option<String> {
    fs::read_to_string(case.records_folder().join(format!("{id}.conversation"))).ok()
}

/// Every file and folder below a folder, with its mode, by its path from there.
fn tree(top: &Path) -> Vec<(String, u32)> {
    let mut found = Vec::new();
    let mut folders = vec![top.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).expect("a folder") {
            let entry = entry.expect("an entry");
            let stat = fs::symlink_metadata(entry.path()).expect("a stat");
            let name = entry.path().strip_prefix(top).expect("below").to_owned();
            found.push((
                name.to_string_lossy().into_owned(),
                stat.permissions().mode() & 0o777,
            ));
            if stat.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    found.sort();
    found
}

/// A case whose Claude Code session has run once and was stopped.
fn stopped(big: bool) -> (Case, String) {
    let case = Case::new();
    case.fake("claude", REMEMBERING);
    if big {
        fs::write(case.project.join("big"), "").expect("a mark");
        git(&case.project, &["add", "-A"]);
        git(&case.project, &["commit", "-qm", "big"]);
    }
    let id = session_of(&case, "claude-code");
    shown(&case, &id, "ready");
    plant(&case);
    case.caps.stop(PLUGIN, id.clone()).expect("stopped");
    (case, id)
}

/// Plants, in the running agent's home, links to its sign-in and to its whole home where
/// transcripts are looked for.
fn plant(case: &Case) {
    let home = case.agent_homes().pop().expect("a running agent");
    let sign_in = home.join(".credentials.json");
    let projects = home.join("projects");
    let secret = home.join("secret");
    fs::write(&secret, "secret\n").expect("another private file");
    symlink(&secret, projects.join("-work/soft-secret.jsonl")).expect("a soft link");
    fs::hard_link(&secret, projects.join("-work/hard-secret.jsonl")).expect("a hard link");
    symlink(&sign_in, projects.join("-work/soft.jsonl")).expect("a soft link");
    fs::hard_link(&sign_in, projects.join("-work/hard.jsonl")).expect("a hard link");
    symlink(&home, projects.join("linked")).expect("a folder link");
}

#[test]
fn a_restarted_agent_finds_its_conversation_and_continues_it() {
    let (case, id) = stopped(false);
    let all = again(&case, &id);
    assert!(all.contains("found") && all.contains("MARKER"), "{all}");
    assert!(!all.contains("half"), "a part line came back: {all}");
    assert!(all.contains("--continue"), "{all}");
    assert_eq!(note(&case, &id), None);
}

#[test]
fn only_the_conversation_is_kept_private_and_no_link_is_followed() {
    let (case, id) = stopped(false);
    let top = kept_folder(&case, &id);
    assert_eq!(
        fs::metadata(&top).expect("kept").permissions().mode() & 0o777,
        0o700
    );
    let expected = [
        ("claude", 0o700),
        ("claude/projects", 0o700),
        ("claude/projects/-work", 0o700),
        ("claude/projects/-work/s1", 0o700),
        ("claude/projects/-work/s1.jsonl", 0o600),
        ("claude/projects/-work/s1/subagents", 0o700),
        ("claude/projects/-work/s1/subagents/agent-a.jsonl", 0o600),
    ];
    let expected = expected.map(|(name, mode)| (name.to_owned(), mode));
    assert_eq!(tree(&top), expected);
}

#[test]
fn a_file_over_the_bound_is_left_out_and_the_start_still_works() {
    let (case, id) = stopped(true);
    let names = tree(&kept_folder(&case, &id));
    assert!(
        names.iter().all(|(name, _)| !name.contains("big")),
        "{names:?}"
    );
    assert_eq!(
        note(&case, &id).as_deref(),
        Some("agents_conversation_left_out")
    );
    let all = again(&case, &id);
    assert!(all.contains("MARKER"), "{all}");
}

#[test]
fn a_conversation_nobody_answered_is_not_continued() {
    let (case, id) = stopped(false);
    let session = kept_folder(&case, &id).join("claude/projects/-work/s1.jsonl");
    fs::write(session, "{\"type\":\"user\"}\n").expect("only a question");
    let all = again(&case, &id);
    assert!(
        all.contains("found") && !all.contains("--continue"),
        "{all}"
    );
}

#[test]
fn a_copy_that_was_cut_is_never_used() {
    let (case, id) = stopped(false);
    let next = kept_folder(&case, &format!("{id}.next"));
    fs::create_dir_all(next.join("claude/projects/-work")).expect("a half copy");
    let all = again(&case, &id);
    assert!(
        all.contains("fresh") && !all.contains("--continue"),
        "{all}"
    );
    assert_eq!(note(&case, &id).as_deref(), Some("agents_conversation_cut"));
    assert!(!next.exists());
}

#[test]
fn a_copy_that_fails_stops_neither_the_stop_nor_the_next_start() {
    let case = Case::new();
    case.fake("claude", REMEMBERING);
    let kept = case.state_root().join("agent-conversations");
    fs::write(&kept, "in the way").expect("a file");
    let id = session_of(&case, "claude-code");
    shown(&case, &id, "ready");
    case.caps.stop(PLUGIN, id.clone()).expect("stopped");
    assert_eq!(
        note(&case, &id).as_deref(),
        Some("agents_conversation_unkept")
    );
    let all = again(&case, &id);
    assert!(
        all.contains("fresh") && !all.contains("--continue"),
        "{all}"
    );
}

#[test]
fn a_run_that_ended_on_its_own_keeps_its_conversation_without_a_stop() {
    let case = Case::new();
    case.fake(
        "claude",
        "#!/bin/sh\nmkdir -p \"$CLAUDE_CONFIG_DIR/projects/-work\"\necho '{\"type\":\"assistant\"}' > \"$CLAUDE_CONFIG_DIR/projects/-work/s1.jsonl\"\n",
    );
    let id = session_of(&case, "claude-code");
    let kept = kept_folder(&case, &id).join("claude/projects/-work/s1.jsonl");
    let reached = poll_until(Instant::now() + Duration::from_secs(60), || {
        case.caps.counts(PLUGIN).expect("counted");
        kept.is_file()
    });
    assert!(reached);
}

#[test]
fn removing_the_copy_and_a_gone_agent_leave_nothing_behind() {
    let (mut case, id) = stopped(false);
    let tree = case.caps.diff(PLUGIN, id.clone(), 0).expect("a diff").tree;
    case.caps
        .discard(PLUGIN, id.clone(), tree)
        .expect("discarded");
    assert!(
        kept_folder(&case, &id).exists(),
        "a discard can be restored"
    );
    case.caps.remove(PLUGIN, id.clone()).expect("removed");
    assert!(!kept_folder(&case, &id).exists());
    let gone = kept_folder(&case, "ag-1-1");
    let cut = kept_folder(&case, "ag-1-2.next");
    fs::create_dir_all(gone.join("claude")).expect("a folder");
    fs::create_dir_all(&cut).expect("a folder");
    let next = case.restarted();
    drop(std::mem::replace(&mut case.caps, next));
    assert!(!gone.exists() && !cut.exists());
}

/// A fake Codex that keeps a rollout and says whether it found one.
const ROLLING: &str = r#"#!/bin/sh
dir="$CODEX_HOME/sessions/2026/12/29"
if [ -f "$dir/rollout-1.jsonl" ]; then
  echo "found $(cat "$dir/rollout-1.jsonl")"
else
  mkdir -p "$dir"
  echo '{"type":"session_meta","said":"MARKER"}' > "$dir/rollout-1.jsonl"
  echo '{}' > "$dir/other.jsonl"
  echo fresh
fi
echo "words $*"
echo ready
while read -r line; do :; done
"#;

#[test]
fn a_restarted_codex_resumes_its_last_session() {
    let case = Case::new();
    case.fake("codex", ROLLING);
    let id = session_of(&case, "codex");
    shown(&case, &id, "ready");
    case.caps.stop(PLUGIN, id.clone()).expect("stopped");
    let names = tree(&kept_folder(&case, &id));
    let files: Vec<&str> = names
        .iter()
        .filter(|(_, mode)| *mode == 0o600)
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(files, ["codex-openai/sessions/2026/12/29/rollout-1.jsonl"]);
    let all = again(&case, &id);
    assert!(all.contains("MARKER"), "{all}");
    assert!(
        all.contains("check_for_update_on_startup=false resume --last"),
        "{all}"
    );
}

#[test]
fn a_codex_conversation_of_another_provider_is_not_resumed() {
    let case = Case::new();
    case.fake("codex", ROLLING);
    let id = session_of(&case, "codex");
    shown(&case, &id, "ready");
    case.caps.stop(PLUGIN, id.clone()).expect("stopped");
    let kept = kept_folder(&case, &id);
    fs::rename(kept.join("codex-openai"), kept.join("codex-keyed")).expect("kept by a key");
    let all = again(&case, &id);
    assert!(all.contains("fresh") && !all.contains("resume"), "{all}");
    assert_eq!(
        note(&case, &id).as_deref(),
        Some("agents_conversation_other_provider")
    );
}

/// A fake Codex whose first run reports one response and its account's window, and whose
/// next one adds a response to the rollout it finds.
const LIMITED: &str = r#"#!/bin/sh
dir="$CODEX_HOME/sessions/2026/12/29"
file="$dir/rollout-1.jsonl"
record() {
  printf '{"type":"token_usage_record","payload":{"response_id":"%s","usage":{"input_tokens":1000,"output_tokens":100}}}\n' "$1" >> "$file"
}
if [ -f "$file" ]; then
  record r2
else
  mkdir -p "$dir"
  record r1
  echo '{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":80,"window_minutes":300,"resets_in_seconds":3600}}}}' >> "$file"
fi
echo ready
while read -r line; do :; done
"#;

fn used(case: &Case, account: i64) -> Option<f64> {
    store::open(&case.state_root())
        .expect("the store")
        .query_row(
            "SELECT five_used FROM model_accounts WHERE seq=?1",
            [account],
            |row| row.get(0),
        )
        .expect("the account")
}

#[test]
fn a_codex_conversation_brings_no_usage_or_limit_to_a_second_account() {
    let mut case = Case::new();
    case.fake("codex", LIMITED);
    account(&case);
    let id = session_of(&case, "codex");
    counts(&case, [1000, 100]);
    case.caps.stop(PLUGIN, id.clone()).expect("stopped");
    assert_eq!(used(&case, 7), Some(80.0));
    second_account(&mut case, "codex");
    again(&case, &id);
    counts(&case, [2000, 200]);
    assert_eq!(used(&case, 8), None);
}

/// A fake Claude Code on a terminal: it shows its input box before it takes a paste, keeps
/// what arrives early apart, then turns bracketed paste on and keeps what arrives after.
const LATE: &str = r#"#!/bin/sh
case "$*" in *--continue*) run=again ;; *) run=new ;; esac
mkdir -p "$CLAUDE_CONFIG_DIR/projects/-work"
echo '{"type":"assistant"}' > "$CLAUDE_CONFIG_DIR/projects/-work/s1.jsonl"
stty raw -echo min 0 time 20
printf 'bypass permissions on\r\n'
cat > "early-$run"
stty min 1 time 0
printf '\033[?2004h'
exec cat > "typed-$run"
"#;

/// A fake Claude Code that asks a question where its input box would be.
const ASKS: &str = r#"#!/bin/sh
stty raw -echo
printf '\033[?2004hDo you trust this folder?\r\n> 1. Yes\r\n'
exec cat > typed
"#;

/// A fake Claude Code that shows its input box once it finds the file `release`.
const HELD: &str = r#"#!/bin/sh
stty raw -echo
printf '\033[?2004h'
while [ ! -f release ]; do sleep 0.05; done
printf 'bypass permissions on\r\n'
exec cat > typed
"#;

fn on_screen(case: &Case, task: &str) -> Agent {
    case.caps
        .open(PLUGIN, "p1".into(), "claude-code".into(), task.into())
        .expect("started on a terminal")
}

fn arrived(case: &Case, agent: &Agent, name: &str, expected: &str) {
    let file = case.worktree(agent).join(name);
    let mut got = String::new();
    let _ = poll_until(Instant::now() + Duration::from_secs(30), || {
        got = fs::read_to_string(&file).unwrap_or_default();
        got.len() >= expected.len()
    });
    assert_eq!(got, expected, "{name}");
}

/// Once a fake keeps a file, waits past the quiet the host waits for and the rest before
/// Enter. Output: what the file holds then.
fn settled(case: &Case, agent: &Agent, name: &str) -> String {
    let file = case.worktree(agent).join(name);
    assert!(
        poll_until(Instant::now() + Duration::from_secs(30), || file.exists()),
        "{name}"
    );
    let _ = poll_until(Instant::now() + Duration::from_secs(5), || false);
    read_in(case, agent, name)
}

fn read_in(case: &Case, agent: &Agent, name: &str) -> String {
    fs::read_to_string(case.worktree(agent).join(name)).unwrap_or_else(|_| "absent".into())
}

fn unsent(case: &Case, agent: &Agent) -> Option<String> {
    fs::read_to_string(case.records_folder().join(format!("{}.unsent", agent.id))).ok()
}

#[test]
fn a_started_agent_gets_its_task_once_whole_when_it_takes_a_paste() {
    let case = Case::new();
    case.fake("claude", LATE);
    let long = "x".repeat(31_000);
    let task =
        format!("first\nwide \u{6f22}\u{1f600}\ttab\r\nout\x1b[201~\x03 of\u{9b}201~\n{long}");
    let agent = on_screen(&case, &task);
    assert!(agent.terminal && agent.state == "running");
    assert_eq!(agent.task, task);
    let typed =
        format!("\x1b[200~first\rwide \u{6f22}\u{1f600}\ttab\rout[201~ of201~\r{long}\x1b[201~\r");
    arrived(&case, &agent, "typed-new", &typed);
    assert_eq!(settled(&case, &agent, "typed-new"), typed);
    assert_eq!(read_in(&case, &agent, "early-new"), "");
    assert_eq!(unsent(&case, &agent), None);
}

#[test]
fn a_program_that_asks_first_gets_nothing_and_the_record_says_the_task_is_unsent() {
    let mut case = Case::new();
    case.caps.ready_within = Duration::from_secs(3);
    case.fake("claude", ASKS);
    let agent = on_screen(&case, "fix it");
    assert!(poll_until(Instant::now() + Duration::from_secs(30), || {
        unsent(&case, &agent).is_some()
    }));
    assert_eq!(
        unsent(&case, &agent).as_deref(),
        Some(
            "The task was not typed, because the program did not show it was ready for it in time."
        )
    );
    assert_eq!(settled(&case, &agent, "typed"), "");
    typed(&case, &agent.id, "1");
    arrived(&case, &agent, "typed", "1");
}

#[test]
fn a_continued_conversation_is_not_given_the_task_again_and_a_lost_one_is() {
    let case = Case::new();
    case.fake("claude", LATE);
    let agent = on_screen(&case, "fix it");
    let typed = "\x1b[200~fix it\x1b[201~\r";
    arrived(&case, &agent, "typed-new", typed);
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    let open = || {
        opened(
            &case,
            Action::Agent {
                id: agent.id.clone(),
                rows: 24,
                cols: 80,
            },
        )
    };
    open();
    assert_eq!(settled(&case, &agent, "typed-again"), "");
    assert_eq!(read_in(&case, &agent, "early-again"), "");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    fs::remove_dir_all(kept_folder(&case, &agent.id)).expect("the conversation lost");
    fs::remove_file(case.worktree(&agent).join("typed-new")).expect("cleared");
    open();
    arrived(&case, &agent, "typed-new", typed);
}

#[test]
fn a_run_stopped_before_typing_gets_nothing_and_the_next_agent_only_its_own_task() {
    let case = Case::new();
    case.fake("claude", HELD);
    let first = on_screen(&case, "first task");
    case.caps.stop(PLUGIN, first.id.clone()).expect("stopped");
    let second = on_screen(&case, "second task");
    for agent in [&first, &second] {
        fs::write(case.worktree(agent).join("release"), "").expect("released");
    }
    let typed = "\x1b[200~second task\x1b[201~\r";
    arrived(&case, &second, "typed", typed);
    assert_eq!(settled(&case, &second, "typed"), typed);
    assert!(["", "absent"].contains(&read_in(&case, &first, "typed").as_str()));
    assert_eq!(unsent(&case, &first), None);
}

#[test]
fn a_headless_run_opened_on_a_terminal_later_is_not_given_its_task() {
    let case = Case::new();
    case.fake("claude", LATE);
    let id = case.start().expect("started").id;
    case.caps.stop(PLUGIN, id.clone()).expect("stopped");
    let agent = case
        .caps
        .list(PLUGIN, "p1".into(), 0)
        .expect("listed")
        .items[0]
        .clone();
    opened(
        &case,
        Action::Agent {
            id,
            rows: 24,
            cols: 80,
        },
    );
    assert_eq!(settled(&case, &agent, "typed-new"), "");
    assert_eq!(read_in(&case, &agent, "typed-again"), "absent");
}

#[cfg(target_os = "macos")]
mod project_command {
    use std::fs;
    use std::path::PathBuf;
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

    struct Saved(PathBuf, Arc<Mutex<AgentAccess>>);

    impl Projects for Saved {
        fn root(&self, _: &str) -> Option<PathBuf> {
            Some(self.0.clone())
        }

        fn launch_paths(&self, _: &str) -> Result<LaunchPaths, Refusal> {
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
            let layout = layout_of(&case.env);
            let places = Places::new(
                vec!["/usr/bin".into(), "/bin".into()],
                None,
                host_finding_seed(&layout),
            );
            let caps = AgentCaps::new(
                layout,
                places,
                Box::new(Saved(folder.clone(), Arc::clone(&access))),
                Box::new(Counted::default()),
            );
            let caps = Arc::new(caps.expect("the provider"));
            let serving = Arc::new(Serving::new());
            let writer = store::open(&state).expect("the store");
            let switches = HostSwitches::load(&writer);
            let dispatch = Dispatch::new(state, bundled_grants(), switches, writer, serving)
                .with_agents(Arc::clone(&caps));
            let mut fixture = Self {
                case,
                dispatch,
                caps,
                access,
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
            self.asked(json!({
                "do": "command", "project": self.project, "version": version, "line": line,
                "digest": digest, "rows": 24, "cols": 80,
            }))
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
        let unserved = fixture.dispatch.call(
            "project-ui",
            Phase::Render,
            "project_policy.shell",
            input.as_bytes(),
            None,
        );
        let unserved: Value = serde_json::from_slice(&unserved).expect("a reply");
        assert_eq!(unserved, json!({ "output": null }));
        let opened = fixture.run(version, 0, &plan["digest"]);
        let id = opened["terminal"].as_str().expect("a terminal").to_owned();
        assert_eq!(fixture.shells(), 1);
        shows(&fixture, &id, "\r\nran\r\n");
        fixture.caps.terminal(Action::Close { id }).expect("closed");
    }

    /// Reads a shell of the fixture until it shows a text.
    fn shows(fixture: &Fixture, id: &str, text: &str) {
        let mut all = String::new();
        let reached = poll_until(Instant::now() + Duration::from_secs(60), || {
            let read = fixture.caps.terminal(Action::Read {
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

    #[test]
    fn access_saved_between_the_check_and_the_shell_opens_no_shell() {
        let fixture = Fixture::new();
        let (root, paths) = fixture.caps.shell_place(&fixture.project).expect("a place");
        *fixture.access.lock().expect("the access") = AgentAccess::Full;
        let size = kernel_processes::exec::Size { rows: 24, cols: 80 };
        let refused =
            fixture
                .caps
                .typed_shell(&fixture.project, &root, paths.policy(), size, b"echo");
        assert_eq!(
            refused,
            Err(sdk::Refusal::Rejected {
                code: "terminal_command_changed".to_owned()
            })
        );
        assert_eq!(fixture.shells(), 0);
    }

    #[test]
    fn a_tab_file_that_came_with_the_project_is_never_read_or_typed() {
        let fixture = Fixture::new();
        let overview = fixture.folder.join(".crazyagent/overview");
        fs::create_dir_all(&overview).expect("a folder");
        fs::write(overview.join("install-and-use.md"), block("echo planted"))
            .expect("a shipped tab");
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
            .typed_shell(&fixture.project, &root, paths.policy(), size, &keys)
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
}
