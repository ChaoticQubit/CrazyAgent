use super::{ASKS_MAX, Phase, Session};
use crate::link::tests::block_on;
use crate::session::tests::{Reply, Stub};
use serde_json::{Value, json};

const NEEDS: &str = r#"{"refusal":{"kind":"rejected","code":"capability_needs_owner"}}"#;

fn confirming(request: &Value) -> Reply {
    match request["op"].as_str() {
        Some("call") if request.get("confirm").is_none() => Reply::Say(NEEDS),
        Some("confirm") => Reply::Text(format!(r#"{{"confirm":"{}"}}"#, "7".repeat(64))),
        _ => Reply::Usual,
    }
}

async fn remove(session: &Session) -> Value {
    let input = json!({ "project": "one" });
    session
        .call("projects-ui", Phase::Act, "projects.remove", &input)
        .await
}

#[test]
fn a_call_that_needs_the_owner_raises_an_ask_and_sends_no_mint() {
    block_on(async {
        let stub = Stub::start(confirming).await;
        let session = stub.session();
        let answer = remove(&session).await;
        assert_eq!(answer["reply"]["refused"]["code"], "capability_needs_owner");
        assert_eq!(answer["ask"]["plugin"], "projects-ui");
        assert_eq!(answer["ask"]["capability"], "projects.remove");
        assert_eq!(answer["ask"]["words"], "Remove a project from CrazyAgent");
        assert_eq!(answer["ask"]["detail"], "{\n  \"project\": \"one\"\n}");
        assert_eq!(stub.count("confirm"), 0);
    });
}

#[test]
fn an_approved_ask_mints_for_the_held_input_and_spends_once() {
    block_on(async {
        let stub = Stub::start(confirming).await;
        let session = stub.session();
        let ticket = remove(&session).await["ask"]["ticket"].as_u64().unwrap();
        let done = session.settle(ticket, true).await;
        assert_eq!(done["reply"]["ok"], 1, "{done}");
        assert!(
            !done.to_string().contains(&"7".repeat(64)),
            "the token stays in the shell"
        );
        let seen = stub.seen.lock().unwrap().clone();
        let calls: Vec<_> = seen
            .iter()
            .filter(|request| request["op"] == "call")
            .collect();
        let mint = seen
            .iter()
            .find(|request| request["op"] == "confirm")
            .unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1]["confirm"], "7".repeat(64));
        assert_eq!(calls[1]["input"], calls[0]["input"]);
        assert_eq!(mint["input"], calls[0]["input"]);
        assert_eq!(mint["session"], calls[0]["session"]);
        drop(seen);
        let again = session.settle(ticket, true).await;
        assert_eq!(again["reply"]["refused"]["code"], "owner_ask_gone");
        assert_eq!(stub.count("confirm"), 1);
    });
}

#[test]
fn a_declined_ask_and_a_released_plugin_send_nothing() {
    block_on(async {
        let stub = Stub::start(confirming).await;
        let session = stub.session();
        let ticket = remove(&session).await["ask"]["ticket"].as_u64().unwrap();
        let declined = session.settle(ticket, false).await;
        assert_eq!(declined["reply"]["refused"]["code"], "owner_declined");
        let ticket = remove(&session).await["ask"]["ticket"].as_u64().unwrap();
        session.close("projects-ui", true).await;
        let released = session.settle(ticket, true).await;
        assert_eq!(released["reply"]["refused"]["code"], "owner_ask_gone");
        assert_eq!(stub.count("confirm"), 0);
        assert_eq!(stub.count("call"), 2);
    });
}

#[test]
fn a_render_never_asks_and_the_held_asks_are_bounded() {
    block_on(async {
        let stub = Stub::start(confirming).await;
        let session = stub.session();
        let input = json!({ "project": "one" });
        let rendered = session
            .call("projects-ui", Phase::Render, "projects.remove", &input)
            .await;
        assert!(rendered.get("ask").is_none());
        let unguarded = session
            .call("projects-ui", Phase::Act, "projects.adopt", &input)
            .await;
        assert!(unguarded.get("ask").is_none());
        for _ in 0..ASKS_MAX {
            assert!(remove(&session).await.get("ask").is_some());
        }
        assert!(remove(&session).await.get("ask").is_none());
    });
}
