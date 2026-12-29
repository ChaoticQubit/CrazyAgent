use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bus_gateway::listener;
use bus_gateway::owner_client::KEYS;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{EXCHANGES_MAX, Phase, Session, State, Timing};
use crate::block_on;

const TOKEN: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
pub(crate) const ID: &str = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";

/// What the stub host does with one request.
#[derive(Clone)]
pub(crate) enum Reply {
    Usual,
    Say(&'static str),
    Text(String),
    Silent,
    Hang,
    Held(Arc<Semaphore>),
}

type Script = Arc<dyn Fn(&Value) -> Reply + Send + Sync>;

/// A framed host on a temporary socket with a capability file beside it, recording every
/// request body it served and the most it served at once.
pub(crate) struct Stub {
    _base: tempfile::TempDir,
    pub(crate) endpoint: PathBuf,
    pub(crate) seen: Arc<Mutex<Vec<Value>>>,
    pub(crate) most: Arc<AtomicUsize>,
}

impl Stub {
    /// Binds and serves inside the running runtime.
    pub(crate) async fn start(script: impl Fn(&Value) -> Reply + Send + Sync + 'static) -> Self {
        let base = tempfile::tempdir().unwrap();
        let run = base.path().canonicalize().unwrap().join("run");
        std::fs::DirBuilder::new().mode(0o700).create(&run).unwrap();
        std::io::Write::write_all(
            &mut std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(run.join(KEYS[1]))
                .unwrap(),
            &[0xc3; 32],
        )
        .unwrap();
        let endpoint = run.join("host.sock");
        let limits = listener::ClientLimits::default();
        let bound = listener::bind(&endpoint, &limits).await.unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let most = Arc::new(AtomicUsize::new(0));
        let now = Arc::new(AtomicUsize::new(0));
        let script: Script = Arc::new(script);
        let (log, peak) = (Arc::clone(&seen), Arc::clone(&most));
        tokio::spawn(listener::serve(bound, limits, move |frame: Vec<u8>| {
            let request: Value = serde_json::from_slice(&frame[4..]).unwrap();
            log.lock().unwrap().push(request.clone());
            let reply = script(&request);
            let (now, peak) = (Arc::clone(&now), Arc::clone(&peak));
            async move {
                peak.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                let usual = match request["op"].as_str().unwrap() {
                    "hello" => format!(r#"{{"token":"{TOKEN}"}}"#),
                    "open" => format!(r#"{{"session":"{ID}"}}"#),
                    "close" => r#"{"closed":true}"#.to_owned(),
                    _ => r#"{"output":1}"#.to_owned(),
                };
                let answer = match reply {
                    Reply::Usual => usual,
                    Reply::Say(text) => text.to_owned(),
                    Reply::Text(text) => text,
                    Reply::Silent => String::new(),
                    Reply::Hang => std::future::pending().await,
                    Reply::Held(gate) => {
                        gate.acquire().await.unwrap().forget();
                        usual
                    }
                };
                now.fetch_sub(1, Ordering::SeqCst);
                answer.into_bytes()
            }
        }));
        Self {
            _base: base,
            endpoint,
            seen,
            most,
        }
    }

    pub(crate) fn session(&self) -> Session {
        Session::new(Ok(self.endpoint.clone()), Box::new(|| false), quick())
    }

    pub(crate) fn count(&self, op: &str) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request["op"] == op)
            .count()
    }
}

pub(crate) fn quick() -> Timing {
    Timing {
        exchange: Duration::from_secs(2),
        retry: Duration::from_millis(5),
    }
}

fn on_call(reply: Reply) -> impl Fn(&Value) -> Reply + Send + Sync {
    move |request| {
        if request["op"] == "call" {
            reply.clone()
        } else {
            Reply::Usual
        }
    }
}

async fn render(session: &Session) -> Value {
    session
        .call("usage", Phase::Render, "usage.read", &json!({}))
        .await
}

async fn act(session: &Session) -> Value {
    session
        .call("usage", Phase::Act, "usage.set", &json!({}))
        .await
}

fn code(answer: &Value) -> &str {
    answer["reply"]["refused"]["code"].as_str().unwrap()
}

#[test]
fn the_call_request_has_exactly_five_keys() {
    block_on(async {
        let stub = Stub::start(|_| Reply::Usual).await;
        let session = stub.session();
        let input = json!({ "confirm": "x", "plugin": "other" });
        let answer = session
            .call("usage", Phase::Render, "usage.read", &input)
            .await;
        assert_eq!(answer, json!({ "reply": { "ok": 1 }, "uncertain": false }));
        let seen = stub.seen.lock().unwrap();
        let ops: Vec<&str> = seen.iter().map(|one| one["op"].as_str().unwrap()).collect();
        assert_eq!(ops, ["hello", "open", "call"]);
        assert_eq!(seen[0]["plugin"], "usage");
        assert_eq!(seen[0]["wire"], 1);
        let packet = format!("43414f3101{}", "c3".repeat(32));
        assert_eq!(seen[0]["packet"], packet.as_str());
        let keys: Vec<&str> = seen[2]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["capability", "input", "op", "phase", "session"]);
        assert_eq!(seen[2]["session"], ID);
        let sent: Value = serde_json::from_str(seen[2]["input"].as_str().unwrap()).unwrap();
        assert_eq!(sent, input);
    });
}

#[test]
fn each_host_reply_shape_becomes_the_plugins_reply() {
    let rows = [
        (r#"{"output":{"a":[1]}}"#, json!({ "ok": { "a": [1] } })),
        (r#"{"output":null}"#, json!({ "ok": null })),
        (
            r#"{"refusal":{"kind":"denied","code":"x"}}"#,
            json!({ "refused": { "kind": "denied", "code": "x" } }),
        ),
        (
            r#"{"refused":"plugin_call_in_render"}"#,
            json!({ "refused": { "kind": "failed", "code": "plugin_call_in_render" } }),
        ),
        (
            r#"{"surprise":1}"#,
            json!({ "refused": { "kind": "failed", "code": "host_reply_malformed" } }),
        ),
        (
            r#"{"refused":"b2b2b2b2"}"#,
            json!({ "refused": { "kind": "failed", "code": "host_reply_malformed" } }),
        ),
        (
            "not json",
            json!({ "refused": { "kind": "failed", "code": "host_reply_malformed" } }),
        ),
    ];
    block_on(async {
        for (sent, expected) in rows {
            let stub = Stub::start(on_call(Reply::Say(sent))).await;
            let answer = render(&stub.session()).await;
            assert_eq!(
                answer,
                json!({ "reply": expected, "uncertain": false }),
                "{sent}"
            );
        }
    });
}

#[test]
fn an_act_call_with_no_frame_is_sent_once() {
    block_on(async {
        let stub = Stub::start(on_call(Reply::Silent)).await;
        let session = stub.session();
        let answer = act(&session).await;
        assert_eq!(code(&answer), "host_unanswered");
        assert_eq!(answer["uncertain"], true);
        assert_eq!(stub.count("call"), 1);
        assert_eq!(session.state(), State::HostSilent);
        let next = render(&session).await;
        assert_eq!(code(&next), "host_unanswered");
        assert_eq!(next["uncertain"], false);
        assert_eq!(stub.count("call"), 1, "a silent host is sent no call");
    });
}

#[test]
fn a_read_with_no_frame_is_retried_once() {
    block_on(async {
        let stub = Stub::start(on_call(Reply::Silent)).await;
        let session = stub.session();
        let answer = render(&session).await;
        assert_eq!(code(&answer), "host_unanswered");
        assert_eq!(answer["uncertain"], false);
        assert_eq!(stub.count("call"), 2);
        assert_eq!(session.state(), State::HostSilent);
    });
}

#[test]
fn a_hung_host_ends_the_call_at_its_deadline() {
    block_on(async {
        let stub = Stub::start(on_call(Reply::Hang)).await;
        let session = Session::new(
            Ok(stub.endpoint.clone()),
            Box::new(|| false),
            Timing {
                exchange: Duration::from_millis(200),
                retry: Duration::from_millis(5),
            },
        );
        let answer = act(&session).await;
        assert_eq!(code(&answer), "exchange_timed_out");
        assert_eq!(answer["uncertain"], true);
    });
}

#[test]
fn a_reply_over_its_bound_is_refused_and_a_request_over_its_bound_is_never_sent() {
    block_on(async {
        let big = "1".repeat(listener::REPLY_BYTES_MAX + 1);
        let stub = Stub::start(on_call(Reply::Text(big))).await;
        let session = stub.session();
        assert_eq!(code(&render(&session).await), "reply_too_large");
        let input = json!({ "text": "x".repeat(listener::FRAME_BYTES_MAX) });
        let answer = session.call("usage", Phase::Act, "usage.set", &input).await;
        assert_eq!(code(&answer), "invalid_frame_length");
        assert_eq!(answer["uncertain"], false);
        assert_eq!(stub.count("call"), 1);
        assert_eq!(session.state(), State::Connected);
    });
}

#[test]
fn a_session_the_host_forgot_is_reopened_once() {
    block_on(async {
        let forgot = AtomicBool::new(true);
        let stub = Stub::start(move |request| {
            if request["op"] == "call" && forgot.swap(false, Ordering::SeqCst) {
                Reply::Say(r#"{"refused":"session_unknown"}"#)
            } else {
                Reply::Usual
            }
        })
        .await;
        let answer = act(&stub.session()).await;
        assert_eq!(answer, json!({ "reply": { "ok": 1 }, "uncertain": false }));
        assert_eq!((stub.count("hello"), stub.count("call")), (2, 2));

        let gone = Stub::start(on_call(Reply::Say(r#"{"refused":"session_unknown"}"#))).await;
        assert_eq!(code(&act(&gone.session()).await), "session_unknown");
        assert_eq!((gone.count("hello"), gone.count("call")), (2, 2));
    });
}

#[test]
fn a_refused_handshake_is_asked_once_more_and_names_the_window_state() {
    let rows = [
        ("hello", r#"{"refused":"hello_refused"}"#, 2, State::Refused),
        (
            "open",
            r#"{"refused":"session_token_refused"}"#,
            2,
            State::Refused,
        ),
        (
            "hello",
            r#"{"refused":"wire_version"}"#,
            1,
            State::WireMismatch,
        ),
        (
            "hello",
            r#"{"refused":"session_token_limit"}"#,
            1,
            State::Connected,
        ),
    ];
    block_on(async {
        for (op, said, asked, state) in rows {
            let stub = Stub::start(move |request| {
                if request["op"] == op {
                    Reply::Say(said)
                } else {
                    Reply::Usual
                }
            })
            .await;
            let session = stub.session();
            let answer = act(&session).await;
            assert_eq!(answer["uncertain"], false, "{said}");
            assert_eq!(stub.count("hello"), asked, "{said}");
            assert_eq!(stub.count("call"), 0, "{said}");
            assert_eq!(session.state(), state, "{said}");
        }
    });
}

#[test]
fn two_calls_at_once_open_one_session() {
    block_on(async {
        let stub = Stub::start(|_| Reply::Usual).await;
        let session = stub.session();
        let (one, two) = tokio::join!(render(&session), render(&session));
        assert_eq!(one, two);
        assert_eq!((stub.count("hello"), stub.count("call")), (1, 2));
    });
}

/// Lets the runtime run whatever is ready until a count of served calls is reached.
async fn calls_reach(stub: &Stub, count: usize) {
    while stub.count("call") < count {
        tokio::task::yield_now().await;
    }
}

/// Spawns render or act calls of one session.
fn spawned(
    session: &Arc<Session>,
    count: usize,
    phase: Phase,
) -> Vec<tokio::task::JoinHandle<Value>> {
    (0..count)
        .map(|_| {
            let session = Arc::clone(session);
            tokio::spawn(
                async move { session.call("usage", phase, "usage.read", &json!({})).await },
            )
        })
        .collect()
}

#[test]
fn at_most_eight_exchanges_run_at_once() {
    block_on(async {
        let gate = Arc::new(Semaphore::new(1));
        let stub = Stub::start(on_call(Reply::Held(Arc::clone(&gate)))).await;
        let session = Arc::new(stub.session());
        render(&session).await;
        let calls = spawned(&session, 32, Phase::Render);
        calls_reach(&stub, 1 + EXCHANGES_MAX).await;
        for _ in 0..1_000 {
            tokio::task::yield_now().await;
        }
        assert_eq!(stub.count("call"), 1 + EXCHANGES_MAX);
        gate.add_permits(32);
        for call in calls {
            assert_eq!(call.await.unwrap()["reply"], json!({ "ok": 1 }));
        }
        assert_eq!(stub.most.load(Ordering::SeqCst), EXCHANGES_MAX);
    });
}

#[test]
fn a_release_ends_the_waiting_calls_and_closes_the_session() {
    block_on(async {
        let gate = Arc::new(Semaphore::new(1));
        let stub = Stub::start(on_call(Reply::Held(Arc::clone(&gate)))).await;
        let session = Arc::new(stub.session());
        render(&session).await;
        let calls = spawned(&session, EXCHANGES_MAX + 1, Phase::Act);
        calls_reach(&stub, 1 + EXCHANGES_MAX).await;
        let closing = {
            let session = Arc::clone(&session);
            tokio::spawn(async move { session.close("usage", true).await })
        };
        tokio::task::yield_now().await;
        gate.add_permits(64);
        closing.await.unwrap();
        let mut ended = 0;
        for call in calls {
            let answer = call.await.unwrap();
            ended += usize::from(answer["reply"]["refused"]["code"] == "sdk_call_ended");
        }
        assert_eq!(
            ended, 1,
            "the call still waiting for a permit is never sent"
        );
        assert_eq!(stub.count("call"), 1 + EXCHANGES_MAX);
        assert_eq!(stub.count("close"), 1);
        render(&session).await;
        assert_eq!(
            stub.count("hello"),
            2,
            "a released plugin opens a new session"
        );
        session.close("usage", false).await;
        render(&session).await;
        assert_eq!(stub.count("hello"), 2, "a stopped plugin keeps its session");
    });
}

#[test]
fn a_reloaded_window_gives_its_sessions_back_and_its_first_pages_are_taken() {
    block_on(async {
        let stub = Stub::start(|_| Reply::Usual).await;
        let session = stub.session();
        render(&session).await;
        session.release("usage", 0).await;
        assert!(
            !session.admit("usage", 0).await,
            "a closed page is turned away"
        );
        render(&session).await;
        let left = session.forget_pages();
        assert!(
            session.admit("usage", 0).await,
            "a new window starts at page 0"
        );
        session.end_all(left).await;
        assert_eq!((stub.count("open"), stub.count("close")), (2, 2));
    });
}

#[test]
fn the_probe_opens_and_closes_a_session_and_the_link_follows_the_host() {
    block_on(async {
        let stub = Stub::start(|_| Reply::Usual).await;
        let session = stub.session();
        assert_eq!(session.link()["state"], "starting");
        let status = session.status().await;
        assert_eq!(
            status,
            json!({ "state": "connected", "connected": true, "failure": null })
        );
        assert_eq!(
            (stub.count("hello"), stub.count("open"), stub.count("close")),
            (1, 1, 1)
        );
        assert_eq!(stub.seen.lock().unwrap()[0]["plugin"], "keys-help");

        let failed = Session::new(Err("why".to_owned()), Box::new(|| false), quick());
        assert_eq!(
            failed.status().await,
            json!({ "state": "host_failed", "connected": false, "failure": "why" })
        );
        let exited = Session::new(Ok(stub.endpoint.clone()), Box::new(|| true), quick());
        assert_eq!(exited.status().await["state"], "host_stopped");
        let absent = stub.endpoint.with_file_name("absent.sock");
        let silent = Session::new(Ok(absent), Box::new(|| false), quick());
        assert_eq!(silent.status().await["state"], "host_silent");

        failed.serve(stub.endpoint.clone());
        assert_eq!(failed.status().await["state"], "connected");
    });
}

#[test]
fn no_command_output_carries_a_token_or_session() {
    block_on(async {
        let stub = Stub::start(|request| match request["capability"].as_str() {
            Some("usage.set") => Reply::Silent,
            _ => Reply::Usual,
        })
        .await;
        let session = stub.session();
        let outputs = [
            session.status().await,
            render(&session).await,
            act(&session).await,
            session.link(),
        ];
        for output in outputs {
            let text = output.to_string();
            for secret in [TOKEN, ID, &"c3".repeat(32)] {
                assert!(!text.contains(secret), "{text}");
            }
        }
    });
}

#[test]
fn a_bundle_name_is_one_to_sixty_four_of_its_letters() {
    for name in ["a", "t3-9", "-", &"p".repeat(64)] {
        assert!(super::is_plugin_name(name), "{name}");
    }
    let long = "p".repeat(65);
    for name in ["", "A", "a_b", "a.b", "a/b", "é", "a ", &long] {
        assert!(!super::is_plugin_name(name), "{name:?}");
    }
}
