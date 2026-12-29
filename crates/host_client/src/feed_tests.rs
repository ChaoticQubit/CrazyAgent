use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use super::{Feed, PAGES_MAX};
use crate::block_on;
use crate::session::State;
use crate::session::tests::{ID, Reply, Stub};

/// The stub's event log: the highest seq, one event per seq, two seqs per page.
fn log(head: &Arc<AtomicU64>) -> impl Fn(&Value) -> Reply + Send + Sync + 'static {
    let head = Arc::clone(head);
    move |request| {
        if request["op"] != "after" {
            return Reply::Usual;
        }
        let after = request["after"].as_u64().unwrap();
        let head = head.load(Ordering::SeqCst);
        let next = head.min(after + 2);
        let events: Vec<Value> = (after..next)
            .map(|seq| {
                json!({
                    "seq": seq + 1, "kind": "plugin.wf.Ran", "at_ms": 1, "body_hex": "5ec2e7",
                })
            })
            .collect();
        Reply::Text(json!({ "events": events, "next": next, "more": next < head }).to_string())
    }
}

fn watch(kinds: &[&str]) -> Value {
    json!([{ "plugin": "usage", "kinds": kinds }])
}

fn kinds(pulled: &Value) -> &Value {
    &pulled["kinds"]
}

#[test]
fn an_event_after_the_cursor_reports_its_kind_once() {
    block_on(async {
        let head = Arc::new(AtomicU64::new(0));
        let stub = Stub::start(log(&head)).await;
        let (session, feed) = (stub.session(), Feed::default());
        let watched = watch(&["wf.Ran", "wf.Ended"]);
        let first = feed.pull(&session, &watched).await.unwrap();
        assert_eq!(kinds(&first), &json!([]));
        head.store(1, Ordering::SeqCst);
        let second = feed.pull(&session, &watched).await.unwrap();
        assert_eq!(kinds(&second), &json!(["wf.Ran"]));
        let third = feed.pull(&session, &watched).await.unwrap();
        assert_eq!(kinds(&third), &json!([]));
        let seen = stub.seen.lock().unwrap();
        let last = seen.last().unwrap();
        assert_eq!(
            *last,
            json!({
                "op": "after", "session": ID, "stem": "wf",
                "kinds": ["Ended", "Ran"], "after": 1,
            })
        );
    });
}

#[test]
fn a_new_watch_over_a_long_history_reports_once_when_it_reaches_the_head() {
    block_on(async {
        let pages = u64::try_from(PAGES_MAX).unwrap();
        let head = Arc::new(AtomicU64::new(2 * (2 * pages + 8)));
        let stub = Stub::start(log(&head)).await;
        let (session, feed) = (stub.session(), Feed::default());
        let watched = watch(&["wf.Ran", "wf.Ended"]);
        for reported in [
            json!([]),
            json!([]),
            json!(["wf.Ended", "wf.Ran"]),
            json!([]),
        ] {
            let pulled = feed.pull(&session, &watched).await.unwrap();
            assert_eq!(kinds(&pulled), &reported);
        }
        head.fetch_add(2 * pages + 2, Ordering::SeqCst);
        let busy = feed.pull(&session, &watched).await.unwrap();
        assert_eq!(
            kinds(&busy),
            &json!(["wf.Ran"]),
            "a caught-up stem is not starved"
        );
    });
}

#[test]
fn a_stem_that_leaves_and_returns_reads_only_what_is_new() {
    block_on(async {
        let head = Arc::new(AtomicU64::new(2));
        let stub = Stub::start(log(&head)).await;
        let (session, feed) = (stub.session(), Feed::default());
        feed.pull(&session, &watch(&["wf.Ran"])).await.unwrap();
        feed.pull(&session, &json!([])).await.unwrap();
        feed.pull(&session, &watch(&["wf.Ran"])).await.unwrap();
        assert_eq!(stub.seen.lock().unwrap().last().unwrap()["after"], 2);
        let grown = feed
            .pull(&session, &watch(&["wf.Ran", "wf.New"]))
            .await
            .unwrap();
        assert_eq!(stub.seen.lock().unwrap().last().unwrap()["after"], 0);
        assert_eq!(kinds(&grown), &json!(["wf.New", "wf.Ran"]));
    });
}

#[test]
fn a_refused_stem_is_dropped_until_its_kinds_change() {
    block_on(async {
        let stub = Stub::start(|request| {
            if request["op"] == "after" {
                Reply::Say(r#"{"refused":"session_kinds_refused"}"#)
            } else {
                Reply::Usual
            }
        })
        .await;
        let (session, feed) = (stub.session(), Feed::default());
        let refused = json!([{ "plugin": "usage", "code": "session_kinds_refused" }]);
        for _ in 0..2 {
            let pulled = feed.pull(&session, &watch(&["wf.Ran"])).await.unwrap();
            assert_eq!(pulled["refused"], refused);
        }
        assert_eq!(stub.count("after"), 1);
        feed.pull(&session, &watch(&["wf.Ran", "wf.Ended"]))
            .await
            .unwrap();
        assert_eq!(stub.count("after"), 2);
        let bare = feed.pull(&session, &watch(&["bare"])).await.unwrap();
        assert_eq!(bare["refused"], refused);
        assert_eq!(stub.count("after"), 2, "a kind with no stem is never sent");
    });
}

#[test]
fn a_pull_returns_no_event_body_and_no_session() {
    block_on(async {
        let head = Arc::new(AtomicU64::new(1));
        let stub = Stub::start(log(&head)).await;
        let (session, feed) = (stub.session(), Feed::default());
        let pulled = feed.pull(&session, &watch(&["wf.Ran"])).await.unwrap();
        let text = pulled.to_string();
        assert!(!text.contains("5ec2e7") && !text.contains(ID), "{text}");
    });
}

#[test]
fn a_silent_host_is_sent_only_the_probe_and_a_frame_brings_it_back() {
    block_on(async {
        let ops = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&ops);
        let stub = Stub::start(move |request| {
            heard.lock().unwrap().push(request["op"].clone());
            if request["op"] == "call" {
                Reply::Silent
            } else {
                Reply::Usual
            }
        })
        .await;
        let (session, feed) = (stub.session(), Feed::default());
        session
            .call("usage", crate::session::Phase::Act, "a.b", &json!({}))
            .await;
        assert_eq!(session.state(), State::HostSilent);
        ops.lock().unwrap().clear();
        let pulled = feed.pull(&session, &watch(&["wf.Ran"])).await.unwrap();
        assert_eq!(*ops.lock().unwrap(), [json!("close")]);
        assert_eq!(pulled["link"]["state"], "connected");
    });
}

#[test]
fn watches_of_another_shape_are_refused_before_any_exchange() {
    let many: Vec<Value> = (0..33)
        .map(|at| json!({ "plugin": format!("p{at}"), "kinds": [] }))
        .collect();
    let rows = [
        json!({}),
        json!(many),
        json!([{ "plugin": "Bad Name", "kinds": [] }]),
        json!([{ "plugin": "usage", "kinds": "wf.Ran" }]),
        json!([{ "plugin": "usage", "kinds": [1] }]),
        watch(&["wf.Ran"; 65]),
    ];
    block_on(async {
        let stub = Stub::start(|_| Reply::Usual).await;
        let (session, feed) = (stub.session(), Feed::default());
        for row in rows {
            let answer = feed.pull(&session, &row).await;
            assert_eq!(answer, Err("watches_invalid"), "{row}");
        }
        assert!(stub.seen.lock().unwrap().is_empty());
    });
}

#[test]
fn a_page_naming_the_clock_is_ticked_without_asking_the_host_for_it() {
    block_on(async {
        let head = Arc::new(AtomicU64::new(0));
        let stub = Stub::start(log(&head)).await;
        let session = stub.session();
        let feed = Feed {
            tick_every: Some(Duration::ZERO),
            ..Feed::default()
        };
        let watched = watch(&["clock.Tick"]);
        let first = feed.pull(&session, &watched).await.unwrap();
        assert_eq!(kinds(&first), &json!([]), "the page was just drawn");
        let second = feed.pull(&session, &watched).await.unwrap();
        assert_eq!(kinds(&second), &json!(["clock.Tick"]));
        assert_eq!(second["refused"], json!([]));
        let asked = stub.seen.lock().unwrap();
        assert!(asked.iter().all(|request| request["stem"] != "clock"));
    });
}

#[test]
fn a_tick_waits_its_time_and_starts_over_once_no_page_asks() {
    block_on(async {
        let head = Arc::new(AtomicU64::new(0));
        let stub = Stub::start(log(&head)).await;
        let session = stub.session();
        let feed = Feed::default();
        let watched = watch(&["clock.Tick"]);
        for _ in 0..3 {
            let pulled = feed.pull(&session, &watched).await.unwrap();
            assert_eq!(kinds(&pulled), &json!([]), "three seconds have not passed");
        }
        feed.pull(&session, &json!([])).await.unwrap();
        assert!(feed.clock.lock().unwrap().is_none());
    });
}

#[test]
fn a_page_naming_the_windows_focus_is_neither_refused_nor_asked_of_the_host() {
    block_on(async {
        let head = Arc::new(AtomicU64::new(0));
        let stub = Stub::start(log(&head)).await;
        let session = stub.session();
        let feed = Feed::default();
        let pulled = feed
            .pull(&session, &watch(&["window.Focused"]))
            .await
            .unwrap();
        assert_eq!(kinds(&pulled), &json!([]));
        assert_eq!(pulled["refused"], json!([]));
        let asked = stub.seen.lock().unwrap();
        assert!(asked.iter().all(|request| request["stem"] != "window"));
    });
}

#[test]
fn a_stem_or_kind_word_is_short_and_plain() {
    for word in ["a", "A-b_9", &"w".repeat(64)] {
        assert!(super::is_word(word), "{word}");
    }
    let long = "w".repeat(65);
    for word in ["", "a.b", "a b", "é", "a\0", &long] {
        assert!(!super::is_word(word), "{word:?}");
    }
}
