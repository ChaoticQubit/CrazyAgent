//! The Changes page by keys alone: a discard that would lose files names them, and a second
//! press goes on without them.

use std::time::{Duration, Instant};

use crazyagent_tui::app::Effect;
use crazyagent_tui::keys::Key;
use serde_json::{Value, json};

mod common;

use common::played::{Client, Host, ledger};

/// One line taken out and one put in, `a new é line`, in base64.
const LINES: &str = "QC5AQCAtMSwxICsxLDEgQEAKLS5hbiBvbGQgbGluZQorLmEgbmV3IMOpIGxpbmUK";
const LOST: [&str; 2] = ["logs/ (no permission to open or move it)", "and 3 more"];

/// A host with one changed file whose agent has files that cannot be kept.
fn changed() -> Host {
    let ok = |value: Value| json!({ "ok": value });
    let file = json!({ "old_path": "src/a.rs", "new_path": "src/a.rs", "status": "modified",
        "old_mode": 33188, "new_mode": 33188, "similarity": null, "binary": false, "hunks": 1 });
    let refused = json!({ "kind": "failed", "code": "agents_ignored_files_not_kept" });
    Host {
        replies: vec![
            (
                "agent_desk.diff",
                ok(
                    json!({ "files": [file], "total": 1, "cut": false, "tree": "a".repeat(40),
                    "pages": 1, "continued": false, "lines": LINES }),
                ),
            ),
            (
                "agent_desk.changes",
                ok(
                    json!({ "files": [{ "path": "src/a.rs", "status": "modified" }], "total": 1,
                    "cut": false }),
                ),
            ),
            ("agent_desk.discard", json!({ "refused": refused })),
            ("agent_desk.unkept", ok(json!({ "files": LOST }))),
            ("agent_desk.discard_without", ok(Value::Null)),
        ],
        ..Host::default()
    }
}

/// Tabs until the drawn cursor sits on the button that says the words, then presses it.
fn press_on(client: &mut Client, words: &str) {
    for _ in 0..100 {
        let shown = client.text(140, 80);
        let mut rests = shown.split('▸').skip(1);
        if rests.any(|rest| rest.trim_start_matches(['[', ' ']).starts_with(words)) {
            return client.press(Key::Enter);
        }
        client.press(Key::Tab);
    }
    panic!("no control says {words}: {}", client.text(140, 80));
}

/// Confirms the waiting call as the owner and answers it. Output: what its prompt said.
fn confirm(client: &mut Client) -> String {
    let shown = client.text(140, 80);
    assert!(shown.contains("Confirm this change"), "{shown}");
    let later = Instant::now() + Duration::from_secs(1);
    client.app.key(&Key::Char('y'), later);
    let effects = client.app.effects().into_iter();
    let confirmed = effects.filter_map(|effect| match effect {
        Effect::Confirmed { page, call, .. } => Some((page, call)),
        _ => None,
    });
    for (page, call) in confirmed {
        let reply = client.host.answer(&call.capability, &call.input);
        client.app.reply(page, call.id, &reply, false);
    }
    client.settle();
    shown
}

fn changes(host: Host) -> Client {
    let mut client = Client::new(host);
    client.app.go(ledger("changes"), Instant::now());
    client.settle();
    client
}

#[test]
fn the_changed_lines_are_drawn() {
    let mut client = changes(changed());
    let shown = client.text(140, 80);
    for words in ["src/a.rs", "an old line", "a new \u{e9} line"] {
        assert!(shown.contains(words), "{words}: {shown}");
    }
}

#[test]
fn a_discard_that_would_lose_files_is_pressed_twice() {
    let mut client = changes(changed());
    press_on(&mut client, "Discard");
    confirm(&mut client);
    let shown = client.text(140, 80);
    for words in LOST {
        assert!(shown.contains(words), "{words}: {shown}");
    }
    assert!(shown.contains("deleted for good"), "{shown}");
    press_on(&mut client, "Discard without these files");
    let asked = confirm(&mut client);
    for words in LOST {
        let row = asked.lines().find(|line| line.contains(words));
        let row = row.unwrap_or_else(|| panic!("{words}: {asked}"));
        assert!(row.starts_with("files") && !row.contains('"'), "{row}");
    }
    let mut sent = client.host.made.iter().rev();
    let (_, sent) = sent
        .find(|(name, _)| name == "agent_desk.discard_without")
        .expect("the second press");
    let wanted = json!({ "id": "ag-1", "tree": "a".repeat(40), "files": LOST });
    assert_eq!(*sent, wanted);
    let shown = client.text(140, 80);
    assert!(shown.contains("Discarded without the files"), "{shown}");
}
