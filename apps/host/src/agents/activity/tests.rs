use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sdk::generated::agents::{Agent, Provide};
use sdk::launch::Role;
use serde_json::Value;

use super::*;
use crate::agents::Projects;
use crate::agents::host::HostProjects;
use crate::agents::now_ms;
use crate::agents::terminal::{Action, Answer};
use crate::agents::tests::{Case, PLUGIN};
use crate::agents::writer::since_boot;
use crate::poll_support::poll_until;

const DOES: &str =
    "#!/bin/sh\nread -r task\nprintf 'secret-output\\n' > added.txt\necho secret-output\n";
const WAITS: &str = "#!/bin/sh\necho ready\nwhile read -r line; do echo got; done\n";
const FAILS: &str = "#!/bin/sh\nread -r task\nexit 3\n";

fn case(script: &str) -> Case {
    let case = Case::new();
    case.fake("claude", script);
    case
}

fn file(case: &Case) -> PathBuf {
    case.state_root().join("activity/p1.jsonl")
}

fn rows(case: &Case) -> Vec<Value> {
    let held = fs::read(file(case)).unwrap_or_default();
    held.split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect()
}

fn column(case: &Case, name: &str) -> Vec<String> {
    rows(case)
        .iter()
        .map(|row| row[name].as_str().expect(name).to_owned())
        .collect()
}

fn kinds(case: &Case) -> Vec<String> {
    column(case, "kind")
}

fn running(case: &Case) -> Agent {
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    agent
}

fn state_of(case: &Case, id: &str) -> State {
    let held = case.caps.held();
    held.records.get(id).expect("a record").state
}

fn ended(case: &Case) -> Agent {
    let agent = case.start().expect("started");
    assert!(poll_until(Instant::now() + Duration::from_secs(60), || {
        case.caps.list(PLUGIN, "p1".into(), 0).expect("listed");
        state_of(case, &agent.id) != State::Running
    }));
    agent
}

fn shown(case: &Case, agent: &Agent) -> String {
    case.caps
        .diff(PLUGIN, agent.id.clone(), 0)
        .expect("a diff")
        .tree
}

fn accept(case: &Case, agent: &Agent, tree: String) -> bool {
    case.caps
        .accept(PLUGIN, agent.id.clone(), tree, "secret-message".into())
        .is_ok()
}

#[test]
fn each_act_is_one_row_in_order_and_outlives_a_restart_and_the_agent() {
    let case = case(DOES);
    let agent = ended(&case);
    assert!(accept(&case, &agent, shown(&case, &agent)));
    case.caps.undo(PLUGIN, agent.id.clone()).expect("undone");
    case.caps
        .discard(PLUGIN, agent.id.clone(), shown(&case, &agent))
        .expect("discarded");
    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");
    case.caps
        .discard(PLUGIN, agent.id.clone(), shown(&case, &agent))
        .expect("discarded");
    case.caps.remove(PLUGIN, agent.id.clone()).expect("removed");
    drop(case.restarted());
    assert_eq!(
        kinds(&case),
        [
            "started",
            "finished",
            "accepted",
            "undone",
            "discarded",
            "restored",
            "discarded"
        ]
    );
    assert_eq!(
        column(&case, "text")[..4],
        [
            "Claude Code started \"fix the thing\"",
            "Claude Code finished \"fix the thing\"",
            "You accepted the changes for \"fix the thing\"",
            "You undid the accept of \"fix the thing\"",
        ]
    );
    assert!(rows(&case).iter().all(|row| {
        row["agent"] == agent.id.as_str()
            && row["goal"] == "fix the thing"
            && row["at_ms"].as_u64() > Some(0)
    }));
    let held = fs::read_to_string(file(&case)).expect("the file");
    assert!(!held.contains("secret"), "{held}");
    let mode = fs::metadata(file(&case))
        .expect("the file")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let root = file(&case)
        .parent()
        .and_then(Path::parent)
        .expect("the state folder")
        .to_path_buf();
    let project = file(&case)
        .file_stem()
        .expect("a name")
        .to_str()
        .expect("text")
        .to_owned();
    let at_ms = rows(&case)[2]["at_ms"].as_u64().expect("a time");
    assert_eq!(accepted(&root), [(project.clone(), at_ms)]);
    let marker = file(&case).with_extension("accepted");
    let mode = fs::metadata(marker).expect("the time").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    forget(&root, &project);
    assert_eq!(accepted(&root), []);
}

#[test]
fn accepting_or_discarding_a_running_agent_is_one_row() {
    for discards in [false, true] {
        let case = case(
            "#!/bin/sh\nprintf 'a\\n' > added.txt\necho ready\nwhile read -r line; do :; done\n",
        );
        let agent = running(&case);
        let tree = shown(&case, &agent);
        if discards {
            case.caps
                .discard(PLUGIN, agent.id.clone(), tree)
                .expect("discarded");
        } else {
            assert!(accept(&case, &agent, tree));
        }
        let kind = if discards { "discarded" } else { "accepted" };
        assert_eq!(kinds(&case), ["started", kind]);
    }
}

#[test]
fn a_refused_act_leaves_no_row() {
    let case = case(WAITS);
    let agent = running(&case);
    assert!(!accept(&case, &agent, "0".repeat(40)));
    assert!(case.caps.undo(PLUGIN, agent.id.clone()).is_err());
    assert_eq!(kinds(&case), ["started"]);
}

#[test]
fn a_stop_says_who_or_why_and_a_restart_is_one_row() {
    let case = case(WAITS);
    let agent = running(&case);
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("restarted");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    case.caps
        .stop(PLUGIN, agent.id.clone())
        .expect("stopped already");
    case.caps
        .restart(PLUGIN, agent.id.clone())
        .expect("restarted");
    case.caps.close(true).expect("closed");
    assert_eq!(
        kinds(&case),
        ["started", "resumed", "stopped", "resumed", "stopped"]
    );
    let text = column(&case, "text");
    assert_eq!(text[1], "Claude Code started again on \"fix the thing\"");
    assert_eq!(text[2], "You stopped Claude Code on \"fix the thing\"");
    assert_eq!(
        text[4],
        "Claude Code was stopped on \"fix the thing\" because CrazyAgent closed"
    );
}

#[test]
fn a_run_that_ends_with_an_error_has_failed() {
    let case = case(FAILS);
    ended(&case);
    assert_eq!(kinds(&case), ["started", "failed"]);
}

#[test]
fn a_host_that_quit_unexpectedly_tells_it_once() {
    let case = case(WAITS);
    running(&case);
    drop(case.restarted());
    drop(case.restarted());
    assert_eq!(kinds(&case), ["started", "stopped"]);
    assert_eq!(
        column(&case, "text")[1],
        "Claude Code was stopped on \"fix the thing\" because CrazyAgent closed unexpectedly"
    );
}

#[test]
fn a_session_writes_from_the_first_thing_typed_in_it() {
    let case = Case::new();
    case.fake("codex", WAITS);
    let open = case.caps.terminal(Action::Project {
        project: "p1".into(),
        harness: Some("codex".into()),
        rows: 24,
        cols: 80,
    });
    let Ok(Answer::Opened(id)) = open else {
        panic!("{open:?}");
    };
    assert_eq!(rows(&case), Vec::<Value>::new());
    for _ in 0..2 {
        case.caps
            .terminal(Action::Input {
                id: id.clone(),
                data_hex: "0d".into(),
            })
            .expect("typed");
    }
    case.caps.stop(PLUGIN, id).expect("stopped");
    assert_eq!(kinds(&case), ["started", "stopped"]);
    assert_eq!(
        column(&case, "text")[0],
        "Codex started \"Interactive session\""
    );
}

#[test]
fn an_agent_of_a_workflow_writes_nothing() {
    let case = case(WAITS);
    let agent = case
        .caps
        .start_new(
            "p1".into(),
            "claude-code".into(),
            "plan".into(),
            None,
            Role::Workflow,
        )
        .expect("started");
    case.caps.stop(PLUGIN, agent.id).expect("stopped");
    assert_eq!(rows(&case), Vec::<Value>::new());
}

#[test]
fn a_log_that_cannot_be_written_stops_no_agent() {
    let case = case(DOES);
    fs::write(case.state_root().join("activity"), "in the way").expect("a file");
    let agent = ended(&case);
    assert_eq!(state_of(&case, &agent.id), State::Finished);
    assert!(accept(&case, &agent, shown(&case, &agent)));
}

#[test]
fn a_broken_line_loses_only_itself() {
    let case = case(FAILS);
    ended(&case);
    let mut held = fs::read(file(&case)).expect("the file");
    held.extend_from_slice(b"\xff torn");
    fs::write(file(&case), held).expect("broken");
    ended(&case);
    assert_eq!(kinds(&case), ["started", "failed", "started", "failed"]);
}

#[test]
fn the_newest_ten_thousand_rows_are_kept() {
    let case = case(WAITS);
    fs::create_dir_all(case.state_root().join("activity")).expect("a folder");
    let old: String = (0..ROWS_MAX)
        .map(|row| format!("{{\"row\":{row}}}\n"))
        .collect();
    fs::write(file(&case), old).expect("old rows");
    running(&case);
    let held = rows(&case);
    assert_eq!(held.len(), ROWS_MAX);
    assert_eq!(held[0]["row"], 1);
    assert_eq!(held[ROWS_MAX - 1]["kind"], "started");
}

#[test]
fn a_goal_is_the_first_line_that_shows_cleaned_and_cut() {
    assert_eq!(
        goal("\u{202e}\n  fix\u{200b}\tthe  bug\r\nsecret"),
        "fix the bug"
    );
    assert_eq!(goal(&"é".repeat(100)), "é".repeat(60));
}

#[test]
fn a_stop_for_lowered_access_says_so() {
    assert_eq!(
        Event::Stopped(Stop::Access).words("Codex", "g"),
        "Codex was stopped on \"g\" because the project's access was lowered"
    );
}

#[test]
fn what_a_terminal_or_the_editor_left_running_is_named_once() {
    let held = tempfile::tempdir().expect("a folder");
    let names = |count: usize| -> Vec<String> {
        (1..=count)
            .map(|at| format!("node (process {at})"))
            .collect()
    };
    for (from, count) in [
        (Leaver::Terminal, 1),
        (Leaver::Terminal, 1),
        (Leaver::Terminal, 0),
        (Leaver::Editor, 1),
        (Leaver::Editor, 2),
        (Leaver::Editor, 5),
    ] {
        note_left(held.path(), "p1", from, &names(count), 7);
    }
    let rows = page(held.path(), "p1", 0).expect("rows").items;
    let told: Vec<&str> = rows.iter().rev().map(|row| row.text.as_str()).collect();
    assert_eq!(
        told,
        [
            "CrazyAgent found a program that a closed terminal of this project left running: node (process 1). Quit it, then try again",
            "CrazyAgent found a program that this project's editor may have left running: node (process 1). Quit it, then try again",
            "CrazyAgent found programs that this project's editor may have left running: node (process 1), node (process 2). Quit them, then try again",
            "CrazyAgent found programs that this project's editor may have left running: node (process 1), node (process 2), node (process 3) and 2 more. Quit them, then try again",
        ]
    );
    assert!(rows.iter().all(|row| row.kind == "end_unknown"));
}

#[test]
fn what_may_keep_the_access_from_before_is_named_or_said_to_be_untold_once() {
    let held = tempfile::tempdir().expect("a folder");
    let names = ["node (process 1)".to_owned(), "perl (process 2)".to_owned()];
    for (from, count) in [
        (Leaver::Terminal, 0),
        (Leaver::Terminal, 0),
        (Leaver::Editor, 0),
        (Leaver::Terminal, 1),
        (Leaver::Terminal, 0),
        (Leaver::Terminal, 1),
        (Leaver::Editor, 2),
    ] {
        note_keeps_access(held.path(), "p1", from, &names[..count], 7);
    }
    let rows = page(held.path(), "p1", 0).expect("rows").items;
    let told: Vec<&str> = rows.iter().rev().map(|row| row.text.as_str()).collect();
    let untold = "CrazyAgent can't tell whether everything that a closed terminal of this project started has ended, so a program may still be running with the access the project had before. Restart this computer to end it for sure";
    assert_eq!(
        told,
        [
            untold,
            "CrazyAgent can't tell whether everything that this project's editor started has ended, so a program may still be running with the access the project had before. Restart this computer to end it for sure",
            "CrazyAgent found a program that a closed terminal of this project left running: node (process 1). It may still have the access the project had before. Quit it, or restart this computer to end it for sure",
            "CrazyAgent found programs that this project's editor may have left running: node (process 1), perl (process 2). They may still have the access the project had before. Quit them, or restart this computer to end it for sure",
        ]
    );
    assert!(rows.iter().all(|row| row.kind == "end_unknown"));
}

#[test]
fn what_was_told_before_this_computer_started_is_told_again() {
    let held = tempfile::tempdir().expect("a folder");
    let now = now_ms();
    let started = now - u64::try_from(since_boot().as_millis()).expect("a time");
    for (at, rows) in [(started - 60_000, 1), (now, 2), (now + 1, 2)] {
        note_keeps_access(held.path(), "p1", Leaver::Terminal, &[], at);
        let told = page(held.path(), "p1", 0).expect("rows").items;
        assert_eq!(told.len(), rows, "{at}");
    }
}

#[test]
fn the_file_goes_with_its_project_and_no_sooner() {
    let case = case(FAILS);
    ended(&case);
    case.caps.forget_activity(br#"{"project":"p1"}"#);
    assert!(file(&case).exists());
    let gone = case.state_root().join("activity/p2.jsonl");
    fs::write(&gone, "{}\n").expect("a file");
    case.caps.forget_activity(br#"{"project":"p2"}"#);
    assert!(!gone.exists());
}

#[test]
fn a_page_is_the_newest_rows_first_and_reads_a_run_that_just_ended() {
    let case = case(FAILS);
    let agent = case.start().expect("started");
    assert!(poll_until(Instant::now() + Duration::from_secs(60), || {
        let read = case.caps.activity(PLUGIN, "p1".into(), 0).expect("read");
        read.items.first().is_some_and(|row| row.kind == "failed")
    }));
    let read = case.caps.activity(PLUGIN, "p1".into(), 0).expect("read");
    assert_eq!((read.items.len(), read.more), (2, false));
    assert_eq!(read.items[1].kind, "started");
    assert_eq!(read.items[1].agent, agent.id);
    assert_eq!(read.items[1].goal, "fix the thing");
}

#[test]
fn a_page_is_sixty_four_rows_and_skips_what_the_host_never_writes() {
    let case = case(FAILS);
    fs::create_dir_all(case.state_root().join("activity")).expect("a folder");
    let line = |at: u64, kind: &str, text: &str| {
        format!(
            "{{\"at_ms\":{at},\"agent\":\"a\",\"kind\":\"{kind}\",\"goal\":\"g\",\"text\":\"{text}\"}}\n"
        )
    };
    let mut held: String = (0..65).map(|at| line(at, "started", "t")).collect();
    held.push_str(&line(100, "ran_a_command", "t"));
    held.push_str(&line(101, "started", &"x".repeat(601)));
    held.push_str("torn");
    fs::write(file(&case), held).expect("rows");
    let first = case.caps.activity(PLUGIN, "p1".into(), 0).expect("read");
    assert_eq!((first.items.len(), first.more), (64, true));
    assert_eq!(first.items[0].at_ms, 64);
    let rest = case.caps.activity(PLUGIN, "p1".into(), 64).expect("read");
    assert_eq!((rest.items.len(), rest.more), (1, false));
    assert_eq!(rest.items[0].at_ms, 0);
    let outside = case.caps.activity(PLUGIN, "../p1".into(), 0).expect("read");
    assert!(outside.items.is_empty());
}

#[test]
fn an_activity_file_that_cannot_be_read_is_not_an_empty_one() {
    let case = Case::new();
    let read = || case.caps.activity(PLUGIN, "p1".into(), 0);
    assert!(read().expect("nothing yet").items.is_empty());
    fs::create_dir_all(file(&case)).expect("a folder where the file goes");
    let refused = read().map(|read| read.items.len());
    let code = "agents_activity_unreadable".into();
    assert_eq!(refused, Err(sdk::Refusal::Failed { code }));
}

#[test]
fn only_a_project_the_store_no_longer_lists_is_removed() {
    let case = Case::new();
    let listed = HostProjects(case.state_root());
    assert!(listed.removed("p1"));
    assert!(!HostProjects(case.state_root().join("absent")).removed("p1"));
}
