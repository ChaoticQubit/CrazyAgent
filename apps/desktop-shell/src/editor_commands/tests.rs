use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::symlink;
use std::sync::Mutex;
use std::time::Duration;

use host_client::session::{Lost, Phase};
use serde_json::{Value, json};

use super::public;
use super::view::{started, workbench};

const TOKEN: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

struct Root {
    held: tempfile::TempDir,
}

impl Root {
    fn new() -> Self {
        let held = tempfile::tempdir().unwrap();
        fs::create_dir(held.path().join("host")).unwrap();
        fs::write(held.path().join("host/token"), TOKEN).unwrap();
        fs::write(held.path().join("host/workspace"), "{}").unwrap();
        fs::write(held.path().join("outside"), TOKEN).unwrap();
        Self { held }
    }

    fn path(&self, name: &str) -> String {
        self.held.path().join(name).to_str().unwrap().to_owned()
    }

    fn reply(&self) -> Value {
        json!({
            "address": "http://127.0.0.1:4100",
            "webview_port": 4100,
            "token_file": self.path("host/token"),
            "workspace": self.path("host/workspace"),
        })
    }

    fn opens(&self, reply: &Value) -> Result<(String, u16), &'static str> {
        workbench(reply, &self.held.path().join("host"))
            .map(|found| (found.address.to_string(), found.webview_port))
    }

    fn with(&self, field: &str, value: Value) -> Result<(String, u16), &'static str> {
        let mut reply = self.reply();
        reply[field] = value;
        self.opens(&reply)
    }
}

#[test]
fn a_good_reply_opens_with_the_token_and_the_workspace() {
    let root = Root::new();
    let (address, port) = root.opens(&root.reply()).unwrap();
    assert_eq!(port, 4100);
    assert!(address.starts_with(&format!("http://127.0.0.1:4100/?tkn={TOKEN}&workspace=")));
}

#[test]
fn an_address_that_is_not_the_loopback_port_opens_nothing() {
    let root = Root::new();
    for address in [
        "http://localhost:4100",
        "https://127.0.0.1:4100",
        "http://127.0.0.1:4101",
        "http://127.0.0.1",
        "http://user@127.0.0.1:4100",
        "http://127.0.0.1:4100/path",
        "http://127.0.0.1:4100.example.com",
        "http://10.0.0.1:4100",
    ] {
        assert_eq!(
            root.with("address", json!(address)),
            Err("editor_address_refused"),
            "{address}"
        );
    }
    assert_eq!(
        root.with("webview_port", json!(0)),
        Err("editor_address_refused")
    );
}

#[test]
fn a_token_file_that_is_not_inside_the_state_root_opens_nothing() {
    let root = Root::new();
    symlink(root.path("outside"), root.path("host/linked")).unwrap();
    for name in ["outside", "host/linked", "host/../outside", "host/absent"] {
        assert_eq!(
            root.with("token_file", json!(root.path(name))),
            Err("editor_token_unreadable"),
            "{name}"
        );
    }
}

#[test]
fn a_token_of_the_wrong_shape_opens_nothing() {
    let root = Root::new();
    for text in ["", "abc", &"g".repeat(64), &"a".repeat(65)] {
        fs::write(root.path("host/token"), text).unwrap();
        assert_eq!(root.opens(&root.reply()), Err("editor_token_unreadable"));
    }
}

#[test]
fn a_workspace_that_is_not_inside_the_state_root_opens_nothing() {
    let root = Root::new();
    assert_eq!(
        root.with("workspace", json!(root.path("outside"))),
        Err("editor_workspace_refused")
    );
}

#[test]
fn the_page_gets_the_state_and_no_path_address_or_token() {
    let reply = json!({
        "state": "downloading", "bytes": 1, "total": 2, "running": false,
        "token_file": "/secret", "address": "http://127.0.0.1:1", "root": "/secret",
    });
    assert_eq!(
        public(reply),
        Ok(json!({ "state": "downloading", "bytes": 1, "total": 2, "running": false }))
    );
    assert_eq!(
        public(json!({ "refused": "editor_closed" })),
        Err("editor_closed".to_owned())
    );
    assert_eq!(
        public(json!({ "refused": "Path /secret" })),
        Err("editor_reply_malformed".to_owned())
    );
    assert_eq!(
        public(json!({ "state": "failed", "code": "/secret" })),
        Err("editor_reply_malformed".to_owned())
    );
}

/// What the host answers each request with, in turn.
struct Host {
    answers: Mutex<VecDeque<Result<Value, Lost>>>,
    asked: Mutex<Vec<String>>,
}

impl Host {
    fn new(answers: Vec<Result<Value, Lost>>) -> Self {
        Self {
            answers: Mutex::new(answers.into()),
            asked: Mutex::default(),
        }
    }

    fn open(&self, within: Duration) -> Result<Value, String> {
        let ask = |_: Phase, action: Value| {
            let asked = action["do"].as_str().unwrap().to_owned();
            self.asked.lock().unwrap().push(asked);
            let answer = self.answers.lock().unwrap().pop_front();
            async move { answer.unwrap_or(Err(Lost::NoFrame("exchange_timed_out"))) }
        };
        tauri::async_runtime::block_on(started(ask, "p1", within, Duration::from_millis(1)))
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn lost() -> Result<Value, Lost> {
    Err(Lost::NoFrame("exchange_timed_out"))
}

#[test]
fn a_start_that_outlasts_one_exchange_is_waited_for() {
    let opened = json!({ "address": "a" });
    let host = Host::new(vec![
        lost(),
        lost(),
        Err(Lost::NotSent("host_unanswered")),
        Ok(json!({ "running": true })),
        Ok(opened.clone()),
    ]);
    assert_eq!(host.open(Duration::from_secs(5)), Ok(opened));
    assert_eq!(host.asked(), ["open", "touch", "touch", "touch", "open"]);
}

#[test]
fn a_start_that_ended_with_no_editor_is_a_failure_and_is_not_started_again() {
    let host = Host::new(vec![lost(), Ok(json!({ "running": false }))]);
    assert_eq!(
        host.open(Duration::from_secs(5)),
        Err("editor_server_start_failed".to_owned())
    );
    assert_eq!(host.asked(), ["open", "touch"]);
}

#[test]
fn a_host_that_never_answers_ends_the_wait() {
    let host = Host::new(Vec::new());
    assert_eq!(
        host.open(Duration::from_millis(20)),
        Err("editor_host_unanswered".to_owned())
    );
}

#[test]
fn a_refused_start_keeps_the_hosts_code() {
    let host = Host::new(vec![Ok(json!({ "refused": "editor_servers_full" }))]);
    assert_eq!(
        host.open(Duration::from_secs(5)),
        Err("editor_servers_full".to_owned())
    );
}
