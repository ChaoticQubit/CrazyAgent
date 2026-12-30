//! The Agents page by keys alone: a file tagged in the task and in a message, and the waiting
//! question answered beside the agents.

use std::time::{Duration, Instant};

use crazyagent_tui::app::{ACT_DWELL_MS, Effect};
use crazyagent_tui::keys::Key;
use serde_json::json;

mod common;

use common::played::{Client, Host, ledger};

fn agents(host: Host) -> Client {
    let mut client = Client::new(host);
    client.app.go(ledger("agents"), Instant::now());
    client.settle();
    client
}

/// Tabs until the drawn cursor sits right before the words.
fn focus_on(client: &mut Client, words: &str) {
    for _ in 0..200 {
        let shown = client.text(100, 80);
        let found = shown.split('▸').skip(1).any(|after| {
            after
                .trim_start_matches(['[', ' ', '(', ')', 'x', '•', '+', '-'])
                .starts_with(words)
        });
        if found {
            return;
        }
        client.press(Key::Tab);
    }
    panic!("no control says {words}: {}", client.text(100, 80));
}

fn press_on(client: &mut Client, words: &str) {
    focus_on(client, words);
    client.press(Key::Enter);
}

fn search(client: &mut Client, words: &str) {
    press_on(client, "Tag a file");
    focus_on(client, "Find a file");
    client.type_in(words);
    client.press(Key::Enter);
}

#[test]
fn a_found_file_is_tagged_in_the_task_by_keys() {
    let mut client = agents(Host::default());
    search(&mut client, "ma");
    assert_eq!(client.host.searched.last().map(String::as_str), Some("ma"));
    press_on(&mut client, "Add to task");
    let shown = client.text(100, 80);
    assert!(shown.contains("@src/main.rs"), "{shown}");
}

#[test]
fn a_found_file_is_tagged_in_one_agents_message_by_keys() {
    let mut client = agents(Host::default());
    press_on(&mut client, "Fix the cart");
    search(&mut client, "ma");
    press_on(&mut client, "Add to message");
    press_on(&mut client, "Send");
    let sent = client
        .host
        .made
        .iter()
        .find(|(name, _)| name == "agent_desk.send");
    let (_, input) = sent.expect("the message is sent");
    assert_eq!(input["text"], "@src/main.rs ", "{input}");
}

#[test]
fn the_waiting_question_is_answered_beside_the_agents_by_keys() {
    let mut client = agents(Host {
        question: Some(5),
        ..Host::default()
    });
    press_on(&mut client, "Answer");
    assert!(client.app.prompt().is_none(), "nothing is picked yet");
    focus_on(&mut client, "SQLite");
    client.press(Key::Down);
    client.press(Key::Char(' '));
    press_on(&mut client, "Answer");
    assert!(client.app.prompt().is_some(), "{}", client.text(100, 80));
    client.text(100, 80);
    client
        .app
        .key(&Key::Char('y'), Instant::now() + Duration::from_secs(1));
    let confirmed = client
        .app
        .effects()
        .into_iter()
        .find_map(|effect| match effect {
            Effect::Confirmed { call, .. } => Some((call.capability, call.input)),
            _ => None,
        });
    let (capability, input) = confirmed.expect("the answer is confirmed");
    assert_eq!(capability, "questions.answer");
    assert_eq!(
        (&input["id"], &input["version"], &input["picks"]),
        (&json!("5"), &json!("3"), &json!([1])),
        "{input}"
    );
}

#[test]
fn a_press_meant_for_one_question_never_settles_the_one_that_slid_into_its_place() {
    for control in ["Dismiss", "Answer"] {
        let mut client = agents(Host {
            question: Some(5),
            ..Host::default()
        });
        press_on(&mut client, "SQLite");
        focus_on(&mut client, control);
        let typed = Instant::now();
        client.host.question = Some(6);
        client.app.feed(&json!({ "link": { "state": "connected" },
            "kinds": ["questions.QuestionsChanged", "agent_desk.AgentsChanged"] }));
        let drawn = typed + Duration::from_millis(1);
        for _ in 0..200 {
            client.app.pump(drawn);
            for effect in client.app.effects() {
                if let Effect::Call { page, call, .. } = effect {
                    let reply = client.host.answer(&call.capability, &call.input);
                    client.app.reply(page, call.id, &reply, false);
                }
            }
        }
        assert!(client.text(100, 80).contains("round 6"), "{control}");
        client.app.key(&Key::Enter, typed);
        client
            .app
            .key(&Key::Enter, drawn + Duration::from_millis(ACT_DWELL_MS / 2));
        client.settle();
        let settled = client
            .host
            .made
            .iter()
            .any(|(name, _)| name == "questions.dismiss");
        assert!(!settled && client.app.prompt().is_none(), "{control}");
        assert!(
            !client.text(100, 80).contains("Pick an option"),
            "{control}"
        );
    }
}
