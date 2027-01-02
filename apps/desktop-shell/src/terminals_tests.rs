use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bus_gateway::listener;
use bus_gateway::owner_client::KEYS;
use host_client::session::{Session, Timing};
use native_terminal::host::{Ending, Fed, Wire};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::*;
use crate::link::tests::block_on;

/// What the stub host answers to one terminal request.
enum Reply {
    Say(&'static str),
    Text(String),
    Silent,
}

/// A framed host on a temporary socket with the desktop's capability beside it, which admits
/// any session and records every request.
struct Stub {
    _base: tempfile::TempDir,
    endpoint: PathBuf,
    seen: Arc<Mutex<Vec<Value>>>,
}

impl Stub {
    async fn start(script: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> Self {
        let base = tempfile::tempdir().unwrap();
        let run = base.path().canonicalize().unwrap().join("run");
        std::fs::DirBuilder::new().mode(0o700).create(&run).unwrap();
        let mut key = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(run.join(KEYS[1]))
            .unwrap();
        std::io::Write::write_all(&mut key, &[0xc3; 32]).unwrap();
        let endpoint = run.join("host.sock");
        let limits = listener::ClientLimits::default();
        let bound = listener::bind(&endpoint, &limits).await.unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(listener::serve(bound, limits, move |frame: Vec<u8>| {
            let request: Value = serde_json::from_slice(&frame[4..]).unwrap();
            log.lock().unwrap().push(request.clone());
            let secret = "a1".repeat(32);
            let answer = match request["op"].as_str().unwrap() {
                "hello" => format!(r#"{{"token":"{secret}"}}"#),
                "open" => format!(r#"{{"session":"{secret}"}}"#),
                "terminal" => match script(&request) {
                    Reply::Say(text) => text.to_owned(),
                    Reply::Text(text) => text,
                    Reply::Silent => String::new(),
                },
                _ => r#"{"closed":true}"#.to_owned(),
            };
            async move { answer.into_bytes() }
        }));
        Self {
            _base: base,
            endpoint,
            seen,
        }
    }

    fn session(&self) -> Session {
        Session::new(
            Ok(self.endpoint.clone()),
            Box::new(|| false),
            Timing::default(),
        )
    }
}

const DONE: &str = r#"{"done":true}"#;

fn output(data_hex: &str, next: u64, ended: bool, exit: &str) -> String {
    format!(
        r#"{{"output":{{"data_hex":"{data_hex}","next":{next},"ended":{ended},"dropped":0,"exit_code":{exit}}}}}"#
    )
}

fn did(request: &Value) -> &str {
    request["action"]["do"].as_str().unwrap_or_default()
}

fn actions(stub: &Stub, name: &str) -> Vec<Value> {
    stub.seen
        .lock()
        .unwrap()
        .iter()
        .filter(|request| request["op"] == "terminal" && did(request) == name)
        .map(|request| request["action"].clone())
        .collect()
}

struct Run {
    wire: mpsc::Sender<Wire>,
    fed: mpsc::UnboundedReceiver<Fed>,
    task: tokio::task::JoinHandle<()>,
}

impl Run {
    fn start(stub: &Stub, replayed: bool) -> Self {
        let session = Arc::new(stub.session());
        let (wire, asked) = mpsc::channel(16);
        let (told, fed) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            pump(&session, "t1", 7, replayed, asked, |fed| {
                let told = told.clone();
                async move {
                    let _ = told.send(fed);
                }
            })
            .await;
        });
        Self { wire, fed, task }
    }

    async fn next(&mut self) -> Fed {
        tokio::time::timeout(Duration::from_secs(5), self.fed.recv())
            .await
            .expect("told in time")
            .expect("the pump still runs")
    }

    async fn finish(self) {
        drop(self.wire);
        tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .expect("the pump ends with its view")
            .unwrap();
    }
}

#[test]
fn typing_goes_once_in_hex_and_the_output_comes_back() {
    block_on(async {
        let reads = Arc::new(AtomicUsize::new(0));
        let typed = Arc::new(AtomicUsize::new(0));
        let (seen_reads, seen_typed) = (Arc::clone(&reads), Arc::clone(&typed));
        let (resized, mut heard) = mpsc::unbounded_channel();
        let stub = Stub::start(move |request| match did(request) {
            "input" => {
                seen_typed.fetch_add(1, Ordering::SeqCst);
                Reply::Say(DONE)
            }
            "read" if seen_typed.load(Ordering::SeqCst) > 0 && request["action"]["from"] == 0 => {
                seen_reads.fetch_add(1, Ordering::SeqCst);
                Reply::Text(output("6c73", 2, false, "null"))
            }
            "read" => Reply::Text(output(
                "",
                request["action"]["from"].as_u64().unwrap(),
                false,
                "null",
            )),
            _ => {
                let _ = resized.send(());
                Reply::Say(DONE)
            }
        })
        .await;
        let mut run = Run::start(&stub, false);
        run.wire.send(Wire::Input(b"ls".to_vec())).await.unwrap();
        let fed = run.next().await;
        assert!(
            matches!(&fed, Fed::Output { view: 7, bytes, quiet: false, .. } if bytes == b"ls"),
            "{fed:?}"
        );
        run.wire
            .send(Wire::Resize { cols: 90, rows: 30 })
            .await
            .unwrap();
        heard.recv().await.expect("the resize arrived");
        run.finish().await;
        let inputs = actions(&stub, "input");
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0]["data_hex"], "6c73");
        assert_eq!(inputs[0]["id"], "t1");
        assert_eq!(actions(&stub, "resize")[0]["cols"], 90);
        assert!(
            actions(&stub, "close").is_empty(),
            "a view going is no close"
        );
    });
}

#[test]
fn a_lost_input_is_not_typed_again_and_the_loss_is_told() {
    block_on(async {
        let stub = Stub::start(|request| match did(request) {
            "input" => Reply::Silent,
            _ => Reply::Text(output("", 0, false, "null")),
        })
        .await;
        let mut run = Run::start(&stub, false);
        run.wire.send(Wire::Input(b"x".to_vec())).await.unwrap();
        let fed = run.next().await;
        assert!(
            matches!(
                fed,
                Fed::Ended {
                    ending: Ending::Lost,
                    ..
                }
            ),
            "{fed:?}"
        );
        run.wire.send(Wire::Input(b"y".to_vec())).await.unwrap();
        run.finish().await;
        assert_eq!(actions(&stub, "input").len(), 1);
    });
}

#[test]
fn an_ended_program_is_told_once_and_read_no_more() {
    block_on(async {
        let stub = Stub::start(|_| Reply::Text(output("6f6b", 2, true, "3"))).await;
        let mut run = Run::start(&stub, false);
        assert!(matches!(run.next().await, Fed::Output { .. }));
        let ended = run.next().await;
        assert!(
            matches!(
                ended,
                Fed::Ended {
                    ending: Ending::Exited(Some(3)),
                    ..
                }
            ),
            "{ended:?}"
        );
        assert!(run.fed.try_recv().is_err());
        run.finish().await;
        assert_eq!(actions(&stub, "read").len(), 1);
    });
}

#[test]
fn a_refused_read_ends_with_the_hosts_code() {
    block_on(async {
        let stub = Stub::start(|_| Reply::Say(r#"{"refused":"terminal_unknown"}"#)).await;
        let mut run = Run::start(&stub, false);
        let ended = run.next().await;
        assert!(
            matches!(&ended, Fed::Ended { ending: Ending::Refused(code), .. } if code == "terminal_unknown"),
            "{ended:?}"
        );
        run.finish().await;
    });
}

#[test]
fn what_was_printed_before_the_view_is_marked_quiet_until_it_is_caught_up() {
    block_on(async {
        let stub = Stub::start(|request| match request["action"]["from"].as_u64() {
            Some(0) => Reply::Text(output("61", 1, false, "null")),
            Some(1) => Reply::Text(output("62", 2, false, "null")),
            _ => Reply::Text(output("", 2, false, "null")),
        })
        .await;
        let mut run = Run::start(&stub, true);
        assert!(matches!(run.next().await, Fed::Output { quiet: true, .. }));
        assert!(matches!(run.next().await, Fed::Output { quiet: false, .. }));
        run.finish().await;
    });
}

#[test]
fn a_full_input_queue_is_waited_for() {
    block_on(async {
        let tries = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&tries);
        let (typed, mut heard) = mpsc::unbounded_channel();
        let stub = Stub::start(move |request| match did(request) {
            "input" if seen.fetch_add(1, Ordering::SeqCst) < 2 => {
                Reply::Say(r#"{"refused":"exec_input_full"}"#)
            }
            "input" => {
                let _ = typed.send(());
                Reply::Say(DONE)
            }
            _ => Reply::Text(output("", 0, false, "null")),
        })
        .await;
        let run = Run::start(&stub, false);
        run.wire.send(Wire::Input(b"z".to_vec())).await.unwrap();
        heard.recv().await.expect("the input was taken");
        run.finish().await;
        assert_eq!(tries.load(Ordering::SeqCst), 3);
    });
}

#[test]
fn an_opening_answers_its_id_or_the_hosts_code_and_is_sent_once() {
    block_on(async {
        let stub = Stub::start(|request| match did(request) {
            "shell" => Reply::Say(r#"{"terminal":"shell-1"}"#),
            _ => Reply::Say(r#"{"refused":"agents_already_running"}"#),
        })
        .await;
        let session = stub.session();
        let shell = Target::Shell {
            project: "p".to_owned(),
        };
        let action = shell.action(24, 80).unwrap().unwrap();
        let opening = open_host(&session, &action).await.unwrap();
        assert_eq!(opening.terminal, "shell-1");
        assert!(!opening.running);
        let agent = Target::Agent {
            id: "a".to_owned(),
            project: Some("p".to_owned()),
        };
        let action = agent.action(24, 80).unwrap().unwrap();
        assert_eq!(
            open_host(&session, &action).await.unwrap_err(),
            "agents_already_running"
        );
        assert_eq!(close_host(&session, "shell-1").await, Ok(()));
        assert_eq!(actions(&stub, "shell").len(), 1);
        assert_eq!(actions(&stub, "close")[0]["id"], "shell-1");
    });
}

#[test]
fn a_session_and_an_attach_name_no_more_than_a_project_a_harness_or_an_agent() {
    block_on(async {
        let stub = Stub::start(|_| Reply::Say(r#"{"terminal":"ag-1","running":true}"#)).await;
        let session = stub.session();
        let target: Target =
            serde_json::from_value(json!({ "kind": "project", "project": "p" })).unwrap();
        let action = target.action(24, 80).unwrap().unwrap();
        assert_eq!(
            action,
            json!({ "do": "project", "project": "p", "rows": 24, "cols": 80 })
        );
        assert!(open_host(&session, &action).await.unwrap().running);
        let named = Target::Project {
            project: "p".to_owned(),
            harness: Some("codex".to_owned()),
        };
        assert_eq!(named.action(1, 2).unwrap().unwrap()["harness"], "codex");
        let attach = Target::Attach {
            id: "ag-1".to_owned(),
            project: "p1".to_owned(),
        };
        assert_eq!(
            attach.action(3, 4).unwrap().unwrap(),
            json!({ "do": "attach", "id": "ag-1", "project": "p1", "rows": 3, "cols": 4 })
        );
        for more in ["folder", "command", "args"] {
            let target = json!({ "kind": "project", "project": "p", more: "/bin/sh" });
            assert!(serde_json::from_value::<Target>(target).is_err(), "{more}");
        }
    });
}

#[test]
fn a_terminals_answer_to_a_query_goes_apart_from_what_the_owner_types() {
    block_on(async {
        let (heard, mut replied) = mpsc::unbounded_channel();
        let stub = Stub::start(move |request| match did(request) {
            "read" => Reply::Text(output(
                "",
                request["action"]["from"].as_u64().unwrap(),
                false,
                "null",
            )),
            _ => {
                let _ = heard.send(());
                Reply::Say(DONE)
            }
        })
        .await;
        let run = Run::start(&stub, false);
        run.wire.send(Wire::Reply(b"ok".to_vec())).await.unwrap();
        replied.recv().await.expect("the reply arrived");
        run.finish().await;
        assert_eq!(actions(&stub, "reply")[0]["data_hex"], "6f6b");
        assert!(actions(&stub, "input").is_empty());
    });
}

#[test]
fn a_page_name_that_is_not_plain_opens_nothing() {
    for target in [
        Target::Shell {
            project: String::new(),
        },
        Target::Agent {
            id: "a\n".to_owned(),
            project: None,
        },
        Target::Session {
            project: "p".to_owned(),
            harness: "h".repeat(129),
        },
        Target::Open {
            terminal: "\u{1b}".to_owned(),
        },
        Target::Project {
            project: "p".to_owned(),
            harness: Some(String::new()),
        },
        Target::Attach {
            id: "a\n".to_owned(),
            project: "p".to_owned(),
        },
        Target::Attach {
            id: "a".to_owned(),
            project: "p\n".to_owned(),
        },
    ] {
        assert_eq!(
            target.action(24, 80),
            Err("terminal_target_invalid"),
            "{target:?}"
        );
    }
    assert_eq!(title_of("a\u{1b}b"), "ab");
    assert_eq!(title_of("\u{7}"), "Terminal");
    assert!(title_of(&"é".repeat(400)).len() <= 256);
}

#[test]
fn the_shell_lists_what_it_opened_and_which_view_shows_it() {
    let terminals = Terminals::default();
    let shell = Target::Shell {
        project: "p1".to_owned(),
    };
    terminals.keep("t", "Shell".to_owned(), &shell);
    assert_eq!(terminals.list()[0].project.as_deref(), Some("p1"));
    assert!(terminals.list()[0].shell);
    assert_eq!(terminals.shown("t", 1), Ok(None));
    assert_eq!(terminals.shown("t", 2), Ok(Some(1)));
    terminals.keep("t", "Shell".to_owned(), &shell);
    assert_eq!(terminals.list()[0].view, Some(2), "kept again, still shown");
    assert_eq!(terminals.shown("u", 3), Err("terminal_unknown"));
    terminals.view_gone(2);
    assert_eq!(terminals.list()[0].view, None);
    assert!(terminals.take("t").is_some());
    assert!(terminals.list().is_empty());
}

#[test]
fn the_real_host_admits_the_terminal_session_and_serves_its_requests() {
    let base = tempfile::tempdir().unwrap();
    let host = crate::link::Sidecar::launch(crate::link::tests::host_over(base.path())).unwrap();
    block_on(async {
        let session = Session::new(
            Ok(host.endpoint().to_path_buf()),
            Box::new(|| false),
            Timing::default(),
        );
        let read = json!({ "do": "read", "id": "shell-none", "from": 0 });
        let reply = ask(&session, Phase::Render, &read).await.unwrap();
        assert_eq!(
            refusal(&reply).as_deref(),
            Some("terminal_unknown"),
            "{reply}"
        );
    });
}

#[test]
fn a_lost_read_is_asked_again_and_the_view_stays() {
    block_on(async {
        let reads = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&reads);
        let stub = Stub::start(move |_| match seen.fetch_add(1, Ordering::SeqCst) {
            0 => Reply::Silent,
            _ => Reply::Text(output("6f6b", 2, true, "0")),
        })
        .await;
        let mut run = Run::start(&stub, false);
        assert!(matches!(run.next().await, Fed::Output { .. }));
        run.finish().await;
    });
}

/// A view that was left drops its wire, which ends the pump: the one thing that reads.
#[tokio::test]
async fn a_view_that_was_left_reads_no_more() {
    let (read, mut reads) = mpsc::unbounded_channel();
    let stub = Stub::start(move |request| {
        let _ = read.send(());
        let from = request["action"]["from"].as_u64().unwrap_or(0);
        Reply::Text(output("", from, false, "null"))
    })
    .await;
    let run = Run::start(&stub, true);
    for _ in 0..3 {
        tokio::time::timeout(Duration::from_secs(5), reads.recv())
            .await
            .expect("the view reads");
    }
    run.finish().await;
}

#[test]
fn the_shells_the_host_kept_are_listed_again_once_each() {
    let terminals = Terminals::default();
    terminals.keep(
        "b",
        "Shell".to_owned(),
        &Target::Shell {
            project: "p1".to_owned(),
        },
    );
    let reply = json!({ "shells": [
        { "terminal": "a", "project": "p1" },
        { "terminal": "b", "project": "p1" },
        { "terminal": "c", "project": "p2" },
        { "terminal": "d\u{7}", "project": "p1" },
        { "terminal": "e" },
    ] });
    terminals.restore(&reply);
    terminals.restore(&reply);
    let listed: Vec<(String, String, Option<String>, bool)> = terminals
        .list()
        .into_iter()
        .map(|each| (each.terminal, each.title, each.project, each.shell))
        .collect();
    let row = |id: &str, title: &str, project: &str| {
        (
            id.to_owned(),
            title.to_owned(),
            Some(project.to_owned()),
            true,
        )
    };
    assert_eq!(
        listed,
        [
            row("a", "Shell 2", "p1"),
            row("b", "Shell", "p1"),
            row("c", "Shell 3", "p2"),
        ]
    );
}

#[test]
fn a_close_tells_only_of_an_end_the_host_could_not_confirm() {
    block_on(async {
        for (reply, told) in [
            (r#"{"done":true}"#, Ok(())),
            (r#"{"refused":"terminal_unknown"}"#, Ok(())),
            (r#"{"refused":"agents_stop_unconfirmed"}"#, Err(UNCONFIRMED)),
        ] {
            let stub = Stub::start(move |_| Reply::Say(reply)).await;
            assert_eq!(close_host(&stub.session(), "shell-1").await, told);
        }
    });
}

#[test]
fn a_shell_put_back_keeps_its_title_and_shows_no_view_and_an_agents_terminal_is_gone() {
    let terminals = Terminals::default();
    let project = "p".to_owned();
    let shell = Target::Shell {
        project: project.clone(),
    };
    let agent = Target::Attach {
        id: "ag-1".to_owned(),
        project,
    };
    for (id, target) in [("shell-1", &shell), ("ag-1", &agent)] {
        terminals.keep(id, format!("My {id}"), target);
        terminals.shown(id, 7).unwrap();
        terminals.put_back(terminals.take(id).unwrap());
    }
    let listed = terminals.list();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].title.as_str(), listed[0].view),
        ("My shell-1", None)
    );
}

#[test]
fn restoring_stops_at_the_most_shells_the_app_holds() {
    let terminals = Terminals::default();
    let shells: Vec<Value> = (0..SHELLS_MAX + 3)
        .map(|at| json!({ "terminal": format!("t{at}"), "project": "p1" }))
        .collect();
    terminals.restore(&json!({ "shells": shells }));
    assert_eq!(terminals.list().len(), SHELLS_MAX);
}

#[test]
fn agents_and_shells_each_have_room_of_their_own() {
    let terminals = Terminals::default();
    let named = |id: usize| Target::Attach {
        id: format!("ag-{id}"),
        project: "p1".to_owned(),
    };
    let session = Target::Session {
        project: "p1".to_owned(),
        harness: "claude".to_owned(),
    };
    let shell = || Target::Shell {
        project: "p1".to_owned(),
    };
    let command = Target::Command {
        project: "p1".to_owned(),
        version: 1,
        line: 0,
        digest: "a".repeat(64),
    };
    for at in 0..TERMINALS_MAX {
        assert!(!terminals.full(&named(at)));
        terminals.keep(&format!("ag-{at}"), "Agent".to_owned(), &named(at));
    }
    assert!(terminals.full(&named(TERMINALS_MAX)) && terminals.full(&session));
    assert!(!terminals.full(&named(3)), "one already kept is no other");
    for at in 0..SHELLS_MAX {
        assert!(!terminals.full(&shell()) && !terminals.full(&command));
        terminals.keep(&format!("shell-{at}"), "Shell".to_owned(), &shell());
    }
    assert!(terminals.full(&shell()) && terminals.full(&command));
    terminals.take("shell-0");
    assert!(!terminals.full(&shell()) && terminals.full(&session));
    terminals.restore(&json!({ "shells": [{ "terminal": "shell-9", "project": "p1" }] }));
    assert_eq!(
        terminals.list().len(),
        TERMINALS_MAX + SHELLS_MAX,
        "a shell comes back beside all the agents"
    );
}

#[test]
fn restored_shells_are_named_in_the_order_they_were_opened() {
    let terminals = Terminals::default();
    terminals.restore(&json!({ "shells": [
        { "terminal": "shell-10", "project": "p1" },
        { "terminal": "shell-2", "project": "p1" },
    ] }));
    let titles: Vec<(String, String)> = terminals
        .list()
        .into_iter()
        .map(|each| (each.terminal, each.title))
        .collect();
    let row = |id: &str, title: &str| (id.to_owned(), title.to_owned());
    assert_eq!(
        titles,
        [row("shell-10", "Shell 2"), row("shell-2", "Shell")]
    );
}

/// A shell whose end is not confirmed is known as such from its close and from the host's list, which
/// also says it of one that is held.
#[test]
fn a_shell_that_is_gone_without_a_confirmed_end_is_listed_as_that() {
    let terminals = Terminals::default();
    let target = Target::Shell {
        project: "p1".to_owned(),
    };
    let unended = || -> Vec<(String, bool)> {
        let listed = terminals.list().into_iter();
        listed.map(|each| (each.terminal, each.unended)).collect()
    };
    let is = |id: &str, unended: bool| (id.to_owned(), unended);
    for id in ["a", "b"] {
        terminals.keep(id, "Shell".to_owned(), &target);
    }
    assert_eq!(unended(), [is("a", false), is("b", false)]);
    terminals.put_back(terminals.take("a").unwrap());
    assert_eq!(unended(), [is("a", true), is("b", false)]);
    terminals.restore(&json!({ "shells": [
        { "terminal": "a", "project": "p1", "unended": true },
        { "terminal": "b", "project": "p1", "unended": true },
        { "terminal": "c", "project": "p1", "unended": true },
        { "terminal": "d", "project": "p1", "unended": false },
    ] }));
    assert_eq!(
        unended(),
        [is("a", true), is("b", true), is("c", true), is("d", false)]
    );
}

/// What one typed request of a stub held: its text and when it arrived.
type Typed = Arc<Mutex<Vec<(String, std::time::Instant)>>>;

/// A stub whose program prints `.` once anything is typed, or ends then when `ends`.
async fn typist(ends: bool) -> (Stub, Typed) {
    let typed: Typed = Arc::default();
    let log = Arc::clone(&typed);
    let stub = Stub::start(move |request| match did(request) {
        "input" => {
            let hex = request["action"]["data_hex"].as_str().unwrap();
            let text = String::from_utf8(bytes_of(hex).unwrap()).unwrap();
            log.lock().unwrap().push((text, std::time::Instant::now()));
            Reply::Say(DONE)
        }
        _ => {
            let from = request["action"]["from"].as_u64().unwrap();
            match log.lock().unwrap().is_empty() || from > 0 {
                true => Reply::Text(output("", from, false, "null")),
                false if ends => Reply::Text(output("", from, true, "0")),
                false => Reply::Text(output("2e", 1, false, "null")),
            }
        }
    })
    .await;
    (stub, typed)
}

fn said(text: &str) -> Wire {
    Wire::Message {
        paste: text.as_bytes().to_vec(),
        enter: b"\r".to_vec(),
    }
}

fn texts(typed: &Typed) -> Vec<String> {
    typed
        .lock()
        .unwrap()
        .iter()
        .map(|(text, _)| text.clone())
        .collect()
}

#[test]
fn a_messages_enter_waits_and_nothing_is_typed_before_it() {
    block_on(async {
        let (stub, typed) = typist(false).await;
        let mut run = Run::start(&stub, false);
        run.wire.send(said("one")).await.unwrap();
        run.wire.send(Wire::Input(b"k".to_vec())).await.unwrap();
        run.wire.send(said("two")).await.unwrap();
        let fed = run.next().await;
        assert!(matches!(&fed, Fed::Output { .. }), "{fed:?}");
        assert_eq!(texts(&typed), ["one"], "output is read while Enter waits");
        run.finish().await;
        assert_eq!(texts(&typed), ["one", "\r", "k", "two", "\r"]);
        let at = typed.lock().unwrap();
        for paste in [0, 3] {
            let rest = at[paste + 1].1.duration_since(at[paste].1);
            assert!(rest >= ENTER_REST, "{rest:?}");
        }
    });
}

#[test]
fn a_view_that_closes_still_has_its_message_entered() {
    block_on(async {
        let (stub, typed) = typist(false).await;
        let run = Run::start(&stub, false);
        run.wire.send(said("one")).await.unwrap();
        run.finish().await;
        assert_eq!(texts(&typed), ["one", "\r"]);
    });
}

#[test]
fn a_program_that_ends_before_enter_is_typed_nothing_more() {
    block_on(async {
        let (stub, typed) = typist(true).await;
        let mut run = Run::start(&stub, false);
        run.wire.send(said("one")).await.unwrap();
        run.wire.send(said("two")).await.unwrap();
        let fed = run.next().await;
        assert!(matches!(&fed, Fed::Ended { .. }), "{fed:?}");
        run.finish().await;
        assert_eq!(texts(&typed), ["one"]);
    });
}

#[test]
fn a_digest_is_64_lowercase_hex_digits() {
    assert!(super::is_digest(&"0123456789abcdef".repeat(4)));
    for wrong in [
        "a".repeat(63),
        "a".repeat(65),
        "A".repeat(64),
        "g".repeat(64),
    ] {
        assert!(!super::is_digest(&wrong), "{wrong}");
    }
    assert!(!super::is_digest(&"\u{e9}".repeat(32)));
    assert!(!super::is_digest(""));
}

#[test]
fn a_message_for_an_agent_goes_to_the_host_whole_and_brings_its_answer_back() {
    block_on(async {
        let stub = Stub::start(|request| match request["action"]["text"].as_str() {
            Some("yes") => Reply::Say(r#"{"refused":"agents_terminal_asking"}"#),
            Some("lost") => Reply::Silent,
            _ => Reply::Say(DONE),
        })
        .await;
        let session = stub.session();
        assert_eq!(message_host(&session, "a1", "go on\nnow").await, Ok(()));
        assert_eq!(
            message_host(&session, "a1", "yes").await,
            Err("agents_terminal_asking".to_owned())
        );
        let longest = "a".repeat(60 * 1024 - 64);
        assert_eq!(message_host(&session, "a1", &longest).await, Ok(()));
        assert_eq!(
            message_host(&session, "a1", "lost").await,
            Err("agents_message_unconfirmed".to_owned())
        );
        assert_eq!(
            message_host(&session, "a1", &"\n".repeat(32 * 1024)).await,
            Err("terminal_message_invalid".to_owned())
        );
        let sent = actions(&stub, "message");
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[2]["text"], longest.as_str());
        assert_eq!(sent[0]["id"], "a1");
        assert_eq!(sent[0]["text"], "go on\nnow");
        assert!(actions(&stub, "input").is_empty());
    });
}

#[test]
fn a_view_tells_whether_a_shell_or_an_agent_is_behind_it() {
    let terminals = Terminals::default();
    let shell = Target::Shell {
        project: "p1".into(),
    };
    let agent = Target::Attach {
        id: "a1".into(),
        project: "p1".into(),
    };
    terminals.keep("s1", "shell".into(), &shell);
    terminals.keep("a1", "agent".into(), &agent);
    terminals.shown("s1", 1).unwrap();
    terminals.shown("a1", 2).unwrap();
    assert_eq!(terminals.behind(1), Some(("s1".to_owned(), true)));
    assert_eq!(terminals.behind(2), Some(("a1".to_owned(), false)));
    assert_eq!(terminals.behind(3), None);
}

#[tokio::test]
async fn typing_and_a_new_size_reach_the_program_while_the_view_is_still_reading() {
    let resized = Arc::new(tokio::sync::Notify::new());
    let heard = Arc::clone(&resized);
    let stub = Stub::start(move |request| match did(request) {
        "read" if request["action"]["from"] == 0 => Reply::Text(output("6c73", 2, false, "null")),
        "read" => Reply::Text(output("", 2, true, "0")),
        "resize" => {
            heard.notify_one();
            Reply::Say(DONE)
        }
        _ => Reply::Say(DONE),
    })
    .await;
    let session = Arc::new(stub.session());
    let (wire, asked) = mpsc::channel(16);
    let (told, mut fed) = mpsc::unbounded_channel();
    let room = Arc::new(tokio::sync::Semaphore::new(0));
    let ready = Arc::clone(&room);
    let task = tokio::spawn(async move {
        pump(&session, "t1", 7, false, asked, |fed| {
            let (told, ready) = (told.clone(), Arc::clone(&ready));
            async move {
                let _ = told.send(fed);
                ready.acquire().await.unwrap().forget();
            }
        })
        .await;
    });
    assert!(matches!(fed.recv().await, Some(Fed::Output { .. })));
    wire.send(Wire::Input(vec![3])).await.unwrap();
    wire.send(Wire::Resize { cols: 90, rows: 30 })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), resized.notified())
        .await
        .expect("sent while the view reads");
    assert_eq!(actions(&stub, "input")[0]["data_hex"], "03");
    assert_eq!(
        actions(&stub, "read").len(),
        1,
        "no read before the view has room"
    );
    room.add_permits(1);
    let ended = tokio::time::timeout(Duration::from_secs(5), fed.recv());
    assert!(matches!(ended.await, Ok(Some(Fed::Ended { .. }))));
    drop(wire);
    room.add_permits(1);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("the pump ends with its view")
        .unwrap();
}

/// A stub whose opening acts answer that they go on, and whose `opening` asks are answered
/// by `after` from the number of asks so far.
async fn starting(after: impl Fn(usize) -> Reply + Send + Sync + 'static) -> Stub {
    let asks = AtomicUsize::new(0);
    Stub::start(move |request| match did(request) {
        "opening" => after(asks.fetch_add(1, Ordering::SeqCst)),
        _ => Reply::Say(r#"{"opening":"4"}"#),
    })
    .await
}

fn shell_action() -> Value {
    let shell = Target::Shell {
        project: "p".to_owned(),
    };
    shell.action(24, 80).unwrap().unwrap()
}

#[test]
fn an_opening_that_goes_on_is_asked_for_until_it_ended() {
    block_on(async {
        let stub = starting(|ask| match ask {
            0 => Reply::Say(r#"{"opening":"4"}"#),
            _ => Reply::Say(r#"{"terminal":"shell-9"}"#),
        })
        .await;
        let opening = open_host(&stub.session(), &shell_action()).await.unwrap();
        assert_eq!(opening.terminal, "shell-9");
        assert_eq!(actions(&stub, "shell").len(), 1);
        let asked = actions(&stub, "opening");
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[0], json!({ "do": "opening", "id": "4" }));
    });
}

#[test]
fn a_reply_lost_while_asking_for_an_opening_is_asked_again() {
    block_on(async {
        let stub = starting(|ask| match ask {
            0..3 => Reply::Silent,
            _ => Reply::Say(r#"{"terminal":"shell-9","running":true}"#),
        })
        .await;
        let opening = open_host(&stub.session(), &shell_action()).await.unwrap();
        assert_eq!(opening.terminal, "shell-9");
        assert_eq!(actions(&stub, "shell").len(), 1);
    });
}

#[test]
fn an_opening_ends_with_the_hosts_refusal_or_as_unanswered() {
    block_on(async {
        for (reply, code) in [
            (r#"{"refused":"agents_no_account"}"#, "agents_no_account"),
            (r#"{"refused":"terminal_opening_unknown"}"#, UNANSWERED),
            (r#"{"refused":"terminal_opening_lost"}"#, UNANSWERED),
        ] {
            let stub = starting(move |_| Reply::Say(reply)).await;
            let ended = open_host(&stub.session(), &shell_action()).await;
            assert_eq!(ended.unwrap_err(), code, "{reply}");
        }
    });
}

#[test]
fn an_opening_is_not_asked_for_past_its_bound() {
    block_on(async {
        let stub = starting(|_| Reply::Say(r#"{"opening":"4"}"#)).await;
        let most = Duration::from_millis(600);
        let ended = open_within(&stub.session(), &shell_action(), most).await;
        assert_eq!(ended.unwrap_err(), UNANSWERED);
        assert!((1..=3).contains(&actions(&stub, "opening").len()));
    });
}

#[test]
fn a_request_that_was_not_sent_and_one_with_no_reply_are_told_apart() {
    block_on(async {
        let stub = Stub::start(|_| Reply::Silent).await;
        let away = stub.endpoint.with_extension("away");
        std::fs::rename(&stub.endpoint, &away).unwrap();
        let session = stub.session();
        let unsent = open_host(&session, &shell_action()).await;
        assert_eq!(unsent.unwrap_err(), UNSENT);
        std::fs::rename(&away, &stub.endpoint).unwrap();
        let unanswered = open_host(&session, &shell_action()).await;
        assert_eq!(unanswered.unwrap_err(), UNANSWERED);
        assert_eq!(actions(&stub, "shell").len(), 1);
    });
}

#[test]
fn a_host_that_fell_silent_is_woken_by_the_next_opening() {
    block_on(async {
        let asks = AtomicUsize::new(0);
        let stub = Stub::start(move |_| match asks.fetch_add(1, Ordering::SeqCst) {
            0 => Reply::Silent,
            _ => Reply::Say(r#"{"terminal":"shell-2"}"#),
        })
        .await;
        let session = stub.session();
        let lost = open_host(&session, &shell_action()).await;
        assert_eq!(lost.unwrap_err(), UNANSWERED);
        let again = open_host(&session, &shell_action()).await.unwrap();
        assert_eq!(again.terminal, "shell-2");
    });
}

#[test]
fn a_terminal_seen_again_is_reached_only_when_the_host_answers() {
    block_on(async {
        let stub = Stub::start(|request| match request["action"]["id"].as_str() {
            Some("gone") => Reply::Say(r#"{"refused":"terminal_unknown"}"#),
            Some("mute") => Reply::Silent,
            _ => Reply::Say(DONE),
        })
        .await;
        let session = stub.session();
        assert_eq!(reach_host(&session, "t1", 24, 80).await, Ok(()));
        assert_eq!(reach_host(&session, "gone", 24, 80).await, Ok(()));
        let mute = reach_host(&session, "mute", 24, 80).await;
        assert_eq!(mute.unwrap_err(), UNANSWERED);
        assert_eq!(actions(&stub, "resize")[0]["cols"], 80);
    });
}

fn typed_hex(stub: &Stub) -> Vec<String> {
    actions(stub, "input")
        .iter()
        .map(|action| action["data_hex"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn keys_that_were_not_sent_are_held_and_typed_in_order() {
    block_on(async {
        let shown = AtomicUsize::new(0);
        let stub = Stub::start(move |request| match did(request) {
            "read" if shown.fetch_add(1, Ordering::SeqCst) == 0 => {
                Reply::Text(output("6f6b", 2, false, "null"))
            }
            "read" => Reply::Text(output("", 2, false, "null")),
            _ => Reply::Say(DONE),
        })
        .await;
        let away = stub.endpoint.with_extension("away");
        let mut run = Run::start(&stub, false);
        assert!(matches!(run.next().await, Fed::Output { .. }));
        std::fs::rename(&stub.endpoint, &away).unwrap();
        run.wire.send(Wire::Input(b"a".to_vec())).await.unwrap();
        run.wire.send(Wire::Input(b"b".to_vec())).await.unwrap();
        let quiet = Duration::from_millis(600);
        let told = tokio::time::timeout(quiet, run.fed.recv()).await;
        assert!(told.is_err(), "the view ended: {told:?}");
        assert_eq!(typed_hex(&stub), Vec::<String>::new());
        std::fs::rename(&away, &stub.endpoint).unwrap();
        run.wire.send(Wire::Input(b"c".to_vec())).await.unwrap();
        run.finish().await;
        assert_eq!(typed_hex(&stub), ["61", "62", "63"]);
    });
}

#[test]
fn more_keys_than_are_held_end_the_view_and_none_is_typed() {
    block_on(async {
        let shown = AtomicUsize::new(0);
        let stub = Stub::start(move |request| match did(request) {
            "read" if shown.fetch_add(1, Ordering::SeqCst) == 0 => {
                Reply::Text(output("6f6b", 2, false, "null"))
            }
            "read" => Reply::Text(output("", 2, false, "null")),
            _ => Reply::Say(DONE),
        })
        .await;
        let away = stub.endpoint.with_extension("away");
        let mut run = Run::start(&stub, false);
        assert!(matches!(run.next().await, Fed::Output { .. }));
        std::fs::rename(&stub.endpoint, &away).unwrap();
        let paste = vec![b'x'; HELD_BYTES_MAX + 1];
        run.wire.send(Wire::Input(paste)).await.unwrap();
        let told = tokio::time::timeout(Duration::from_secs(2), run.fed.recv()).await;
        assert!(
            matches!(
                told,
                Ok(Some(Fed::Ended {
                    ending: Ending::Lost,
                    ..
                }))
            ),
            "{told:?}"
        );
        std::fs::rename(&away, &stub.endpoint).unwrap();
        run.finish().await;
        assert_eq!(typed_hex(&stub), Vec::<String>::new());
    });
}

#[test]
fn keys_held_too_long_end_the_view_and_are_never_typed() {
    block_on(async {
        let shown = AtomicUsize::new(0);
        let stub = Stub::start(move |request| match did(request) {
            "read" if shown.fetch_add(1, Ordering::SeqCst) == 0 => {
                Reply::Text(output("6f6b", 2, false, "null"))
            }
            "read" => Reply::Text(output("", 2, false, "null")),
            _ => Reply::Say(DONE),
        })
        .await;
        let away = stub.endpoint.with_extension("away");
        let mut run = Run::start(&stub, false);
        assert!(matches!(run.next().await, Fed::Output { .. }));
        std::fs::rename(&stub.endpoint, &away).unwrap();
        run.wire.send(Wire::Input(b"a".to_vec())).await.unwrap();
        let told = tokio::time::timeout(Duration::from_secs(9), run.fed.recv()).await;
        assert!(
            matches!(
                told,
                Ok(Some(Fed::Ended {
                    ending: Ending::Lost,
                    ..
                }))
            ),
            "{told:?}"
        );
        std::fs::rename(&away, &stub.endpoint).unwrap();
        run.finish().await;
        assert_eq!(typed_hex(&stub), Vec::<String>::new());
    });
}
