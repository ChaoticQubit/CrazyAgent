use serde_json::{Value, json};

use super::super::codex::{Heard, Lines, Protocol, WAITING_MAX};
use super::{Case, PLUGIN};
use sdk::generated::agents::Provide;

/// A fake `codex app-server`: it answers the handshake, asks to run a command, keeps what
/// it was told and ends each turn.
const APP_SERVER: &str = r#"#!/bin/sh
read -r initialize
echo 'a log line that is no frame'
echo '{"id":1,"result":{"userAgent":"fake"}}'
read -r initialized
read -r thread
printf '%s\n' "$@" > argv.txt
printf '{"id":2,"result":{"thread":{"id":"t1"},"cwd":"%s","approvalPolicy":"never","approvalsReviewer":"user","sandbox":{"type":"dangerFullAccess"}}}\n' "$(pwd -P)"
n=3
while read -r turn; do
  printf '%s\n' "$turn" >> turns.jsonl
  printf '{"id":%s,"result":{"turn":{"id":"u%s","status":"inProgress"}}}\n' "$n" "$n"
  echo '{"id":"ask-1","method":"item/commandExecution/requestApproval","params":{}}'
  read -r reply
  printf '%s\n' "$reply" >> replies.jsonl
  printf '{"method":"turn/completed","params":{"threadId":"t1","turn":{"id":"u%s","status":"completed"}}}\n' "$n"
  echo "turn-done-$n"
  n=$((n+1))
done
"#;

fn thread_reply(cwd: &str) -> Value {
    json!({"id": 2, "result": {
        "thread": {"id": "t1"}, "cwd": cwd, "approvalPolicy": "never",
        "approvalsReviewer": "user", "sandbox": {"type": "dangerFullAccess"},
    }})
}

fn opened() -> Protocol {
    opened_with(Vec::new())
}

fn opened_with(hooks: Vec<String>) -> Protocol {
    let (mut protocol, first) = Protocol::new("/w".into(), "the task".into(), hooks);
    assert_eq!(first["method"], "initialize");
    let next = protocol
        .receive(&json!({"id": 1, "result": {}}))
        .expect("initialized");
    assert_eq!(next[0]["method"], "initialized");
    assert_eq!(next[1]["method"], "thread/start");
    assert_eq!(next[1]["params"]["cwd"], "/w");
    protocol
}

#[test]
fn a_thread_with_other_powers_than_asked_is_refused() {
    for (field, value) in [
        ("cwd", json!("/elsewhere")),
        ("approvalPolicy", json!("on-request")),
        ("approvalsReviewer", json!("auto_review")),
        ("sandbox", json!({"type": "readOnly"})),
        ("thread", json!({})),
    ] {
        let mut protocol = opened();
        let mut reply = thread_reply("/w");
        reply["result"][field] = value;
        assert_eq!(
            protocol.receive(&reply),
            Err("agents_codex_protocol"),
            "{field}"
        );
    }
}

#[test]
fn hooks_are_taken_only_when_codex_lists_each_as_trusted_and_on() {
    let hook = |key: &str, enabled: bool, trust: &str| json!({"key": key, "enabled": enabled, "trustStatus": trust});
    let good = || hook("a", true, "trusted");
    let list = |hooks: &[Value]| json!({"id": 0, "result": {"data": [{"hooks": hooks}]}});
    let none = json!({"id": 0, "result": {"data": [{"hooks": [], "errors": [{"message": "x"}]}]}});
    for (answer, said) in [
        (
            list(&[good(), hook("b", true, "trusted")]),
            Some(Heard::Taken),
        ),
        (
            list(&[good(), hook("b", false, "trusted")]),
            Some(Heard::Left(1)),
        ),
        (
            list(&[good(), hook("b", true, "modified")]),
            Some(Heard::Left(1)),
        ),
        (
            list(&[good(), hook("b", true, "untrusted")]),
            Some(Heard::Left(1)),
        ),
        (list(&[good()]), Some(Heard::Left(1))),
        (none, Some(Heard::Left(2))),
        (json!({"id": 0, "result": {"data": []}}), None),
        (json!({"id": 0, "result": {}}), None),
        (json!({"id": 0, "error": {"code": -32600}}), None),
    ] {
        let mut protocol = opened_with(vec!["a".into(), "b".into()]);
        let asked = protocol.receive(&thread_reply("/w")).expect("asked");
        assert_eq!(asked[0]["method"], "hooks/list");
        assert_eq!(asked[0]["params"], json!({"cwds": ["/w"]}));
        assert_eq!(
            (&asked[1]["method"], &asked[1]["id"]),
            (&json!("turn/start"), &json!(3))
        );
        assert_eq!(protocol.receive(&answer), Ok(Vec::new()));
        assert_eq!(protocol.heard(), said, "{answer}");
        let done = json!({"method": "turn/completed",
            "params": {"threadId": "t1", "turn": {"id": "u1"}}});
        protocol.receive(&done).expect("ended");
        let later = said.is_none().then_some(Heard::Unsaid);
        assert_eq!(protocol.heard(), later, "{answer}");
    }
}

#[test]
fn a_launch_with_no_hook_asks_nothing_of_them() {
    let mut protocol = opened();
    let asked = protocol.receive(&thread_reply("/w")).expect("a turn");
    assert_eq!(asked.len(), 1);
    protocol
        .receive(&json!({"id": 0, "result": {"data": [{"hooks": []}]}}))
        .expect("passed over");
    assert_eq!(protocol.heard(), None);
}

#[test]
fn a_message_waits_for_the_running_turn_and_an_interrupt_names_it() {
    let mut protocol = opened();
    let turn = protocol.receive(&thread_reply("/w")).expect("a turn");
    assert_eq!(turn[0]["method"], "turn/start");
    assert_eq!(turn[0]["params"]["input"][0]["text"], "the task");
    assert!(protocol.interrupt().is_empty(), "the turn has no id yet");
    assert!(protocol.say("next".into()).expect("queued").is_empty());
    let stop = protocol
        .receive(&json!({"id": 3, "result": {"turn": {"id": "u1"}}}))
        .expect("started");
    assert_eq!(stop[0]["method"], "turn/interrupt");
    assert_eq!(stop[0]["params"], json!({"threadId": "t1", "turnId": "u1"}));
    let other = json!({"method": "turn/completed",
        "params": {"threadId": "child", "turn": {"id": "u9"}}});
    assert!(protocol.receive(&other).expect("passed over").is_empty());
    let done = json!({"method": "turn/completed",
        "params": {"threadId": "t1", "turn": {"id": "u1"}}});
    let next = protocol.receive(&done).expect("next");
    assert_eq!(next[0]["params"]["input"][0]["text"], "next");
}

#[test]
fn every_request_of_the_server_is_answered_and_nothing_is_approved() {
    let mut protocol = opened();
    for (method, expected) in [
        (
            "item/commandExecution/requestApproval",
            json!({"id": 9, "result": {"decision": "decline"}}),
        ),
        (
            "item/fileChange/requestApproval",
            json!({"id": 9, "result": {"decision": "decline"}}),
        ),
        (
            "item/permissions/requestApproval",
            json!({"id": 9, "result": {"permissions": {}, "scope": "turn"}}),
        ),
    ] {
        let reply = protocol
            .receive(&json!({"id": 9, "method": method, "params": {}}))
            .expect("answered");
        assert_eq!(reply, vec![expected], "{method}");
    }
    let unknown = protocol
        .receive(&json!({"id": 9, "method": "item/tool/call"}))
        .expect("answered");
    assert_eq!(unknown[0]["error"]["code"], -32601);
}

#[test]
fn the_waiting_messages_are_bounded() {
    let mut protocol = opened();
    for _ in 1..WAITING_MAX {
        protocol.say("x".into()).expect("room");
    }
    assert_eq!(protocol.say("x".into()), Err("agents_messages_full"));
}

#[test]
fn a_line_that_lost_bytes_is_skipped_to_its_end() {
    let mut lines = Lines::default();
    assert_eq!(lines.push(b"one\ntw", false), vec![b"one".to_vec()]);
    assert_eq!(lines.push(b"lf\nthree\n", true), vec![b"three".to_vec()]);
}

#[test]
fn a_codex_agent_takes_its_task_and_messages_through_the_app_server() {
    let case = Case::new();
    case.fake("codex", APP_SERVER);
    let agent = case
        .caps
        .start(PLUGIN, "p1".into(), "codex".into(), "fix the thing".into())
        .expect("started");
    case.printed(&agent, "turn-done-3");
    case.caps
        .send(PLUGIN, agent.id.clone(), "and the other".into())
        .expect("sent");
    case.printed(&agent, "turn-done-4");
    let folder = case.worktree(&agent);
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).expect(name);
    let turns = read("turns.jsonl");
    assert!(turns.contains("fix the thing") && turns.contains("and the other"));
    assert!(read("replies.jsonl").contains(r#""decision":"decline""#));
    let argv = read("argv.txt");
    assert!(argv.contains("app-server"), "{argv}");
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
}
