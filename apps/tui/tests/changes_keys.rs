//! The Changes page as the terminal app draws it.

use std::time::Instant;

use serde_json::{Value, json};

mod common;

use common::played::{Client, Host, ledger};

/// One line taken out and one put in, `a new é line`, in base64.
const LINES: &str = "QC5AQCAtMSwxICsxLDEgQEAKLS5hbiBvbGQgbGluZQorLmEgbmV3IMOpIGxpbmUK";

/// A host with one changed file.
fn changed() -> Host {
    let ok = |value: Value| json!({ "ok": value });
    let file = json!({ "old_path": "src/a.rs", "new_path": "src/a.rs", "status": "modified",
        "old_mode": 33188, "new_mode": 33188, "similarity": null, "binary": false, "hunks": 1 });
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
        ],
        ..Host::default()
    }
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
