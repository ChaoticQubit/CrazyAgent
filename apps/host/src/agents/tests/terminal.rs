use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide};

use super::usage::{account, counted, counts};
use super::{Case, KEEPS_IN_BOX, PLUGIN, git, signed_in_as};
use crate::agents::Projects;
use crate::agents::project_move::AtWork;
use crate::agents::terminal::{
    Action, Answer, Counted, SHELLS_HELD_MAX, interactive, only_wheel, replied, serve,
};
use crate::agents::{Accounts, Picked};
use crate::poll_support::poll_until;
use crate::project_policy::LaunchPaths;
use crate::store;
use crazyagent_plugin_harnesses::launch::Account;
use kernel_processes::exec::End;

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

/// What a terminal's output says, without its sequences for colour, cursor and title.
fn said(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let mut rest = text.chars();
    let mut said = String::new();
    while let Some(next) = rest.next() {
        match next {
            '\u{1b}' => match rest.next() {
                Some('[') => drop(rest.find(|last| ('\u{40}'..='\u{7e}').contains(last))),
                Some(']') => drop(rest.find(|last| matches!(last, '\u{7}' | '\u{1b}'))),
                _ => {}
            },
            next => said.push(next),
        }
    }
    said
}

/// What git says is read whatever colour it is in, and nothing a program prints is lost.
#[test]
fn a_coloured_answer_is_read_as_its_words() {
    let told = "\u{1b}[?2004l\r\u{1b}[31m??\u{1b}[m new.txt\r\n\u{1b}]0;title\u{7}done [1]";
    assert_eq!(said(told.as_bytes()), "\r?? new.txt\r\ndone [1]");
}

/// Reads a terminal until it says a text, its sequences left out. Output: all it said.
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
        all = said(&data);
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

#[test]
fn only_whole_reports_of_the_wheel_are_a_turn_of_it() {
    for turn in ["\x1b[<64;10;5M", "\x1b[<65;1;1M\x1b[<65;1;1M"] {
        assert!(only_wheel(turn.as_bytes()), "{turn:?}");
    }
    for keys in [
        "",
        "\r",
        "\x1b[A",
        "\x1bOB",
        "\x1b[<0;10;5M",
        "\x1b[<64;10;5m",
        "\x1b[<64;;5M",
        "\x1b[<64;1;5",
        "\x1b[<64;1;5;5M",
        "\x1b[<64;1;5Mx",
        "x\x1b[<64;1;5M",
        "\x1b[<64;1;5M\r\x1b[<64;1;5M",
        "\x1b[<64;1;5MM\x1b[<64;1;5M",
    ] {
        assert!(!only_wheel(keys.as_bytes()), "{keys:?}");
    }
    assert!(!only_wheel(b"\x1b[<64;1;\xffM"));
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

#[test]
fn a_shell_that_prints_faster_than_it_is_read_loses_nothing() {
    let case = Case::new();
    let id = opened(
        &case,
        Action::Shell {
            project: "p1".into(),
            rows: 24,
            cols: 80,
        },
    );
    typed(
        &case,
        &id,
        "seq -f 'number %08.0f' 200000; echo done-$((1+1))\r",
    );
    shown(&case, &id, "number 00000001");
    let lost = poll_until(Instant::now() + Duration::from_secs(1), || {
        let read = case.caps.terminal(Action::Read {
            id: id.clone(),
            from: 0,
        });
        matches!(read, Ok(Answer::Output { dropped, .. }) if dropped > 0)
    });
    assert!(!lost, "output nobody read is dropped");
    let (mut all, mut from) = (Vec::new(), 0);
    let whole = poll_until(Instant::now() + Duration::from_secs(60), || {
        loop {
            let read = case.caps.terminal(Action::Read {
                id: id.clone(),
                from,
            });
            let Ok(Answer::Output {
                data,
                next,
                dropped,
                ..
            }) = read
            else {
                panic!("the shell is not readable");
            };
            assert_eq!(dropped, 0, "output lost after {from}");
            from = next;
            if data.is_empty() {
                return String::from_utf8_lossy(&all).contains("done-2");
            }
            all.extend_from_slice(&data);
        }
    });
    assert!(whole, "the shell never finished");
    let all = String::from_utf8_lossy(&all);
    let numbers = all
        .split(['\r', '\n'])
        .filter(|line| line.starts_with("number 0"));
    assert_eq!(numbers.count(), 200_000);
    case.caps.terminal(Action::Close { id }).expect("closed");
}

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
    let answer = case.caps.terminal(shell);
    if no_cover(&answer) {
        assert_eq!(case.caps.running().expect("none"), 0);
        return;
    }
    let Ok(Answer::Opened(id)) = answer else {
        panic!("{answer:?}");
    };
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

#[test]
fn the_open_shells_are_listed_with_their_project_until_they_end() {
    let case = Case::new();
    let listed = || case.caps.terminal(Action::Shells {}).expect("the shells");
    assert_eq!(listed(), Answer::Shells(Vec::new()));
    let shell = || Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    };
    let kept = opened(&case, shell());
    let only_kept = || {
        poll_until(Instant::now() + Duration::from_secs(20), || {
            listed()
                == Answer::Shells(vec![Counted {
                    terminal: kept.clone(),
                    project: "p1".to_owned(),
                    unended: false,
                }])
        })
    };
    let long = "/usr/bin/head -c 200000 /dev/zero | /usr/bin/tr '\\000' x; exit\r";
    for (way, line) in ["exit\r", long].into_iter().enumerate() {
        let ended = opened(&case, shell());
        typed(&case, &ended, line);
        assert!(only_kept(), "way {way}");
    }
    assert_eq!(case.caps.at_work("p1"), Some(AtWork::Shell));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&replied(
            case.caps.terminal(Action::Shells {})
        ))
        .expect("a reply"),
        serde_json::json!({ "shells": [{ "terminal": kept, "project": "p1", "unended": false }] })
    );
    case.caps
        .terminal(Action::Close { id: kept })
        .expect("closed");
    assert_eq!(listed(), Answer::Shells(Vec::new()));
    assert_eq!(
        case.caps.at_work("p1"),
        None,
        "the two that ended stay open"
    );
}

#[test]
fn a_shell_the_host_ended_is_told_of_as_gone_also_by_a_read_that_was_under_way() {
    let case = Case::new();
    let shell = Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    };
    let id = opened(&case, shell);
    typed(&case, &id, "printf 'la%s\\n' st\r");
    shown(&case, &id, "last");
    let run = case.caps.held.look().shells[&id].run;
    let taken = case.caps.held().shells.remove(&id);
    assert!(taken.is_some());
    assert_ne!(case.caps.shell_table.kill(run.0, run.1), Ok(End::Open));
    let Ok(Answer::Output {
        data, next, ended, ..
    }) = case.caps.read_on(&id, run, 0)
    else {
        panic!("what it printed is still read");
    };
    assert!(said(&data).contains("last") && !ended, "{}", said(&data));
    refused(case.caps.read_on(&id, run, next), "terminal_unknown");
    case.caps.shell_table.stop(run.0, run.1).expect("taken off");
    refused(case.caps.read_on(&id, run, next), "terminal_unknown");
}

#[test]
fn shells_that_ended_and_were_not_closed_keep_no_new_one_from_opening() {
    let case = Case::new();
    let shell = || Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    };
    let read = |id: &String| {
        case.caps.terminal(Action::Read {
            id: id.clone(),
            from: 0,
        })
    };
    let end = |ids: &[String]| {
        ids.iter().for_each(|id| typed(&case, id, "exit\r"));
        let none_left = |open: &[Counted]| open.iter().all(|each| !ids.contains(&each.terminal));
        assert!(poll_until(
            Instant::now() + Duration::from_secs(20),
            || matches!(case.caps.terminal(Action::Shells {}), Ok(Answer::Shells(open)) if none_left(&open))
        ));
    };
    let mut all: Vec<String> = (0..4).map(|_| opened(&case, shell())).collect();
    refused(case.caps.terminal(shell()), "terminal_shells_full");
    let kept = all.remove(0);
    end(&all);
    while all.len() + 1 < SHELLS_HELD_MAX {
        all.push(opened(&case, shell()));
        end(&all[all.len() - 1..]);
    }
    assert!(
        all.iter().all(|id| read(id).is_ok()),
        "all of them are kept"
    );
    opened(&case, shell());
    refused(read(&all[0]), "terminal_unknown");
    assert!(all[1..].iter().all(|id| read(id).is_ok()), "one made room");
    assert!(read(&kept).is_ok(), "never one that runs");
}

#[cfg(target_os = "macos")]
struct Unbounded(PathBuf);

#[cfg(target_os = "macos")]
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

/// Whether a launch over a hidden folder was refused as this Linux lets no program cover one.
fn no_cover(answer: &Result<Answer, Refusal>) -> bool {
    let code = "linux_hidden_needs_namespaces".to_owned();
    let refused = cfg!(target_os = "linux") && *answer == Err(Refusal::Failed { code });
    if refused {
        println!("this computer covers no folder");
    }
    refused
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
    let caps = Arc::new(case.restarted());
    let answer = |json: serde_json::Value| String::from_utf8(serve(Some(&caps), json));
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
        (
            serde_json::json!({"do": "opening", "id": "1"}),
            "terminal_opening_unknown",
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
    case.caps.remove(PLUGIN, id.clone()).expect("done");
    assert!(kept_folder(&case, &id).exists(), "it can still be restored");
    case.caps.restore(PLUGIN, id.clone()).expect("restored");
    let copy = case.project.join(".crazyagent/worktrees").join(&id);
    fs::write(copy.join("work.txt"), "work\n").expect("a file");
    let tree = case.caps.diff(PLUGIN, id.clone(), 0).expect("a diff").tree;
    case.caps
        .accept(PLUGIN, id.clone(), tree, "agent: work".into())
        .expect("accepted");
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
printf '\342\224\200\342\224\200\r\n\342\235\257 \r\n\342\224\200\342\224\200\r\nbypass permissions on\r\n'
cat > "early-$run"
stty min 1 time 0
printf '\033[?2004h'
KEEPS "typed-$run"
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
n=0; while [ ! -f release ] && [ $n -lt 2400 ]; do sleep 0.05; n=$((n+1)); done
KEEPS typed
"#;

/// A fake Claude Code that opens a question over the task it was just given.
const ASKS_LATE: &str = r#"#!/bin/sh
stty raw -echo
printf '\033[?2004h\342\224\200\342\224\200\r\n\342\235\257 \r\n\342\224\200\342\224\200\r\nbypass permissions on\r\n'
exec /usr/bin/perl -e 'open(my $out, ">", "typed");
while (sysread(STDIN, my $got, 65536)) { syswrite($out, $got); syswrite(STDOUT, "\x1b[2J\x1b[H\xe2\x9d\xaf 1. Yes\r\n  2. No\r\n") }'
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
    case.fake("claude", &LATE.replace("KEEPS ", KEEPS_IN_BOX));
    let long = "x".repeat(31_000);
    let task =
        format!("first\nwide \u{6f22}\u{1f600}\ttab\r\nout\x1b[201~\x03 of\u{9b}201~\n{long}");
    let agent = on_screen(&case, &task);
    assert!(agent.terminal && agent.state == "running");
    assert_eq!(agent.task, task);
    let typed =
        format!("\x1b[200~first\rwide \u{6f22}\u{1f600}\ttab\rout[201~ of201~\r{long}\x1b[201~ \r");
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
fn a_question_that_opens_over_a_task_gets_no_enter_and_the_record_says_so() {
    let case = Case::new();
    case.fake("claude", ASKS_LATE);
    let agent = on_screen(&case, "fix it");
    assert!(poll_until(Instant::now() + Duration::from_secs(30), || {
        unsent(&case, &agent).is_some()
    }));
    assert_eq!(
        unsent(&case, &agent).as_deref(),
        Some(
            "The task was pasted into the program's terminal and may not have been sent, because the program may be asking something."
        )
    );
    assert_eq!(read_in(&case, &agent, "typed"), "\x1b[200~fix it\x1b[201~");
}

#[test]
fn a_continued_conversation_is_not_given_the_task_again_and_a_lost_one_is() {
    let case = Case::new();
    case.fake("claude", &LATE.replace("KEEPS ", KEEPS_IN_BOX));
    let agent = on_screen(&case, "fix it");
    let typed = "\x1b[200~fix it\x1b[201~ \r";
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
    case.fake("claude", &HELD.replace("KEEPS ", KEEPS_IN_BOX));
    let first = on_screen(&case, "first task");
    case.caps.stop(PLUGIN, first.id.clone()).expect("stopped");
    let second = on_screen(&case, "second task");
    for agent in [&first, &second] {
        fs::write(case.worktree(agent).join("release"), "").expect("released");
    }
    let typed = "\x1b[200~second task\x1b[201~ \r";
    arrived(&case, &second, "typed", typed);
    assert_eq!(settled(&case, &second, "typed"), typed);
    assert!(["", "absent"].contains(&read_in(&case, &first, "typed").as_str()));
    assert_eq!(unsent(&case, &first), None);
}

#[test]
fn a_headless_run_opened_on_a_terminal_later_is_not_given_its_task() {
    let case = Case::new();
    case.fake("claude", &LATE.replace("KEEPS ", KEEPS_IN_BOX));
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

#[cfg(target_os = "linux")]
mod linux_shell;

mod leftovers;
mod project_command;

mod shell_apart;
mod unsure;

#[test]
fn a_task_worded_like_the_session_is_still_an_agents_task() {
    let case = Case::new();
    case.fake("claude", &LATE.replace("KEEPS ", KEEPS_IN_BOX));
    let agent = on_screen(&case, "Interactive session");
    let typed = "\x1b[200~Interactive session\x1b[201~ \r";
    arrived(&case, &agent, "typed-new", typed);
    let counts = case.caps.counts(PLUGIN).expect("counts").items;
    assert_eq!(
        counts.iter().map(|each| each.running).collect::<Vec<_>>(),
        [1]
    );
    let opened = case
        .caps
        .terminal(crate::agents::terminal::Action::Project {
            project: "p1".into(),
            harness: None,
            rows: 24,
            cols: 80,
        })
        .expect("opened");
    assert!(
        !matches!(&opened, crate::agents::terminal::Answer::Running(id) if *id == agent.id),
        "it is not taken for the project's terminal"
    );
    case.caps.close(true).expect("closed");
}

#[test]
fn only_startup_files_of_a_home_inside_the_state_root_are_removed() {
    use crate::agents::terminal::remove_shell_startup;
    let dir = tempfile::tempdir().expect("tempdir");
    let base = dir.path().canonicalize().expect("resolves");
    let root = base.join("state");
    let home = root.join("home");
    let beside = base.join("state-two");
    for folder in [&home, &beside] {
        fs::create_dir_all(folder).expect("a folder");
    }
    let startup = [".zshenv", ".zshrc", ".bashrc", ".profile", ".kshrc"];
    for folder in [&root, &home, &beside] {
        for name in startup.iter().chain(&[".history", "kept"]) {
            fs::write(folder.join(name), b"x").expect("a file");
        }
    }
    assert_eq!(remove_shell_startup(&root, &root), Ok(()));
    assert_eq!(remove_shell_startup(&beside, &root), Ok(()));
    assert_eq!(remove_shell_startup(&home, &root), Ok(()));
    for name in startup {
        assert!(root.join(name).exists(), "{name}");
        assert!(beside.join(name).exists(), "{name}");
        assert!(!home.join(name).exists(), "{name}");
    }
    assert!(home.join(".history").exists() && home.join("kept").exists());
    assert_eq!(remove_shell_startup(&home, &root), Ok(()));
}
