use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use native_terminal::host::{Ending, Fed, Wire};
use serde_json::Value;
use tokio::sync::mpsc;

use super::*;
use crate::link::tests::block_on;
use crate::session::tests::{Reply, Stub};

const DONE: &str = r#"{"done":true}"#;

fn output(data_hex: &str, next: u64, ended: bool, exit: &str) -> String {
    format!(
        r#"{{"output":{{"data_hex":"{data_hex}","next":{next},"ended":{ended},"dropped":0,"exit_code":{exit}}}}}"#
    )
}

fn did(request: &Value) -> &str {
    request["action"]["do"].as_str().unwrap_or_default()
}

/// A host whose terminal echoes what was typed, one reply per action.
fn terminal(
    script: impl Fn(&Value) -> Reply + Send + Sync + 'static,
) -> impl Fn(&Value) -> Reply + Send + Sync + 'static {
    move |request| match request["op"].as_str() {
        Some("terminal") => script(request),
        _ => Reply::Usual,
    }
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
        let stub = Stub::start(terminal(move |request| match did(request) {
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
        }))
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
        let stub = Stub::start(terminal(|request| match did(request) {
            "input" => Reply::Silent,
            _ => Reply::Text(output("", 0, false, "null")),
        }))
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
        let stub = Stub::start(terminal(|_| Reply::Text(output("6f6b", 2, true, "3")))).await;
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
        let stub = Stub::start(terminal(|_| {
            Reply::Say(r#"{"refused":"terminal_unknown"}"#)
        }))
        .await;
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
        let stub = Stub::start(terminal(|request| {
            match request["action"]["from"].as_u64() {
                Some(0) => Reply::Text(output("61", 1, false, "null")),
                Some(1) => Reply::Text(output("62", 2, false, "null")),
                _ => Reply::Text(output("", 2, false, "null")),
            }
        }))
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
        let stub = Stub::start(terminal(move |request| match did(request) {
            "input" if seen.fetch_add(1, Ordering::SeqCst) < 2 => {
                Reply::Say(r#"{"refused":"exec_input_full"}"#)
            }
            "input" => {
                let _ = typed.send(());
                Reply::Say(DONE)
            }
            _ => Reply::Text(output("", 0, false, "null")),
        }))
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
        let stub = Stub::start(terminal(|request| match did(request) {
            "shell" => Reply::Say(r#"{"terminal":"shell-1"}"#),
            _ => Reply::Say(r#"{"refused":"agents_already_running"}"#),
        }))
        .await;
        let session = stub.session();
        let shell = Target::Shell {
            project: "p".to_owned(),
        };
        let action = shell.action(24, 80).unwrap().unwrap();
        assert_eq!(open_host(&session, &action).await.unwrap(), "shell-1");
        let agent = Target::Agent { id: "a".to_owned() };
        let action = agent.action(24, 80).unwrap().unwrap();
        assert_eq!(
            open_host(&session, &action).await.unwrap_err(),
            "agents_already_running"
        );
        close_host(&session, "shell-1").await;
        assert_eq!(actions(&stub, "shell").len(), 1);
        assert_eq!(actions(&stub, "close")[0]["id"], "shell-1");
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
        },
        Target::Session {
            project: "p".to_owned(),
            harness: "h".repeat(129),
        },
        Target::Open {
            terminal: "\u{1b}".to_owned(),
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
    terminals.keep("t", "Shell".to_owned());
    assert_eq!(terminals.shown("t", 1), Ok(None));
    assert_eq!(terminals.shown("t", 2), Ok(Some(1)));
    assert_eq!(terminals.shown("u", 3), Err("terminal_unknown"));
    terminals.view_gone(2);
    assert_eq!(terminals.list()[0].view, None);
    assert!(terminals.take("t").is_some());
    assert!(terminals.list().is_empty());
}
