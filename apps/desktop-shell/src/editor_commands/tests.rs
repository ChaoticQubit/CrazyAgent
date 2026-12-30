use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::symlink;
use std::sync::Mutex;
use std::time::Duration;

use host_client::session::{Lost, Phase};
use serde_json::{Value, json};

use super::view::{started, workbench};
use super::wanted::{answer, request};
use super::{Action, public, seats};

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
fn a_network_the_host_does_not_call_open_is_held_closed() {
    let root = Root::new();
    let held = |reply: &Value| {
        let found = workbench(reply, &root.held.path().join("host"));
        found.map(|found| found.held)
    };
    let mut reply = root.reply();
    assert_eq!(held(&reply), Ok(true));
    for (said, wanted) in [
        (json!(false), true),
        (json!("yes"), true),
        (json!(true), false),
    ] {
        reply["network_open"] = said;
        assert_eq!(held(&reply), Ok(wanted), "{reply}");
    }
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
        self.open_while(within, || true)
    }

    fn open_while(&self, within: Duration, wanted: impl Fn() -> bool) -> Result<Value, String> {
        let ask = |_: Phase, action: Value| {
            let asked = action["do"].as_str().unwrap().to_owned();
            self.asked.lock().unwrap().push(asked);
            let answer = self.answers.lock().unwrap().pop_front();
            async move { answer.unwrap_or(Err(Lost::NoFrame("exchange_timed_out"))) }
        };
        let pause = Duration::from_millis(1);
        tauri::async_runtime::block_on(started(ask, "p1", wanted, within, pause))
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

fn lost() -> Result<Value, Lost> {
    Err(Lost::NoFrame("exchange_timed_out"))
}

fn starting() -> Result<Value, Lost> {
    Ok(json!({ "starting": true }))
}

const LONG: Duration = Duration::from_secs(5);

#[test]
fn a_start_is_followed_until_it_listens_and_then_opened() {
    let opened = json!({ "address": "a" });
    let host = Host::new(vec![
        starting(),
        starting(),
        Ok(json!({ "running": true })),
        Ok(opened.clone()),
    ]);
    assert_eq!(host.open(LONG), Ok(opened));
    assert_eq!(host.asked(), ["open", "progress", "progress", "open"]);
}

#[test]
fn a_start_refused_however_late_keeps_the_hosts_code() {
    let host = Host::new(vec![
        starting(),
        starting(),
        Ok(json!({ "refused": "editor_server_exited" })),
    ]);
    assert_eq!(host.open(LONG), Err("editor_server_exited".to_owned()));
    assert_eq!(host.asked(), ["open", "progress", "progress"]);
}

#[test]
fn answers_lost_during_a_start_are_asked_for_again() {
    let opened = json!({ "address": "a" });
    let host = Host::new(vec![
        starting(),
        lost(),
        Err(Lost::NotSent("host_connect_failed")),
        Err(Lost::NotSent("host_unanswered")),
        Ok(json!({ "running": true })),
        Ok(opened.clone()),
    ]);
    assert_eq!(host.open(LONG), Ok(opened));
    assert_eq!(
        host.asked(),
        [
            "open", "progress", "progress", "progress", "progress", "open"
        ]
    );
}

#[test]
fn a_lost_open_is_asked_again_before_any_question_about_a_start() {
    let opened = json!({ "address": "a" });
    let host = Host::new(vec![
        lost(),
        Err(Lost::NotSent("host_unanswered")),
        Ok(opened.clone()),
    ]);
    assert_eq!(host.open(LONG), Ok(opened));
    assert_eq!(host.asked(), ["open", "open", "open"]);
}

#[test]
fn a_restarted_host_that_knows_of_no_start_is_asked_to_open_once_more() {
    let opened = json!({ "address": "a" });
    let gone = || Ok(json!({ "running": false }));
    let host = Host::new(vec![starting(), gone(), Ok(opened.clone())]);
    assert_eq!(host.open(LONG), Ok(opened));
    assert_eq!(host.asked(), ["open", "progress", "open"]);
    let host = Host::new(vec![starting(), gone(), starting(), gone()]);
    assert_eq!(
        host.open(LONG),
        Err("editor_server_start_failed".to_owned())
    );
    assert_eq!(host.asked(), ["open", "progress", "open", "progress"]);
}

#[test]
fn a_start_nobody_waits_for_is_followed_no_further() {
    let host = Host::new(vec![starting()]);
    assert_eq!(
        host.open_while(LONG, || false),
        Err("editor_open_left".to_owned())
    );
    assert_eq!(host.asked(), ["open"]);
}

#[test]
fn a_host_that_never_answers_or_never_finishes_ends_the_wait() {
    let within = Duration::from_millis(20);
    assert_eq!(
        Host::new(Vec::new()).open(within),
        Err("editor_host_unanswered".to_owned())
    );
    let endless = Host::new((0..10_000).map(|_| starting()).collect());
    assert_eq!(
        endless.open(within),
        Err("editor_server_start_timeout".to_owned())
    );
}

#[test]
fn a_refused_open_keeps_the_hosts_code_and_an_unreachable_host_is_not_waited_for() {
    let host = Host::new(vec![Ok(json!({ "refused": "editor_servers_full" }))]);
    assert_eq!(host.open(LONG), Err("editor_servers_full".to_owned()));
    let host = Host::new(vec![Err(Lost::NotSent("host_connect_failed"))]);
    assert_eq!(host.open(LONG), Err("host_connect_failed".to_owned()));
    assert_eq!(host.asked(), ["open"]);
}

#[test]
fn the_open_editors_reach_the_page_as_ids_and_names_only() {
    let reply = json!({"open": [
        {"project": "a-1", "name": "Alpha\u{202e}\n", "token_file": "/x"},
        {"project": "../up", "name": "Up"},
        {"name": "No id"},
    ], "address": "http://127.0.0.1:1"});
    assert_eq!(
        seats(&reply),
        Ok(json!({"open": [{"project": "a-1", "name": "Alpha"}]}))
    );
    let long = json!({"open": vec![json!({"project": "p", "name": "n".repeat(500)}); 50]});
    let shown = seats(&long).unwrap();
    assert_eq!(shown["open"].as_array().unwrap().len(), 16);
    assert_eq!(shown["open"][0]["name"].as_str().unwrap().len(), 128);
    assert_eq!(
        seats(&json!({"refused": "editor_closed"})),
        Err("editor_closed".to_owned())
    );
    assert_eq!(seats(&json!({})), Err("editor_reply_malformed".to_owned()));
}

fn action(sent: Value) -> Action {
    serde_json::from_value(sent).unwrap()
}

#[test]
fn a_saved_command_is_planned_and_run_by_its_line_and_digest_alone() {
    let digest = "ab".repeat(32);
    let plan = action(json!({ "plan": { "version": 3, "line": 1 } }));
    let (phase, body) = request(&plan, "p1").unwrap().unwrap();
    assert_eq!(phase, Phase::Act);
    assert_eq!(
        body,
        json!({ "do": "run_plan", "project": "p1", "version": 3, "line": 1 })
    );
    let run = action(json!({ "run": { "version": 3, "line": 1, "digest": digest } }));
    let (_, body) = request(&run, "p1").unwrap().unwrap();
    assert_eq!(
        body,
        json!({ "do": "run", "project": "p1", "version": 3, "line": 1, "digest": digest })
    );
    let forged = action(json!({ "run": { "version": 3, "line": 1, "digest": "ls" } }));
    assert_eq!(
        request(&forged, "p1").err().as_deref(),
        Some("editor_command_invalid")
    );
    let typed = json!({ "run": { "version": 3, "line": 1, "digest": digest, "text": "ls" } });
    assert!(serde_json::from_value::<Action>(typed).is_err());
    assert_eq!(request(&action(json!("state")), "p1"), Ok(None));
}

#[test]
fn a_plan_of_any_level_reaches_the_owner_and_a_run_answers_without_the_terminal() {
    let plan = action(json!({ "plan": { "version": 3, "line": 1 } }));
    let digest = "ab".repeat(32);
    let told = json!({ "plan": {
        "line": "make", "folder": "/a", "project": "a", "access": "own_branch",
        "network": "open", "mode": "type_only", "digest": digest,
    } });
    assert_eq!(answer(&plan, &told).unwrap()["access"], "own_branch");
    let run = action(json!({ "run": { "version": 3, "line": 1, "digest": digest } }));
    assert_eq!(
        answer(&run, &json!({ "terminal": "shell-1" })),
        Ok(json!({ "ran": true }))
    );
    assert_eq!(
        answer(&run, &json!({ "refused": "editor_not_listening" })),
        Err("editor_not_listening".to_owned())
    );
    assert_eq!(
        answer(&run, &json!({})),
        Err("editor_reply_malformed".to_owned())
    );
}

#[test]
fn the_page_is_told_only_whether_the_editor_asks_for_the_changes_page() {
    let page = action(json!("page"));
    let (phase, body) = request(&page, "p1").unwrap().unwrap();
    assert_eq!(phase, Phase::Render);
    assert_eq!(body, json!({ "do": "page", "project": "p1" }));
    let told = json!({ "changes": true, "project": "p2" });
    assert_eq!(answer(&page, &told), Ok(json!({ "changes": true })));
    for (reply, code) in [
        (json!({ "refused": "editor_not_open" }), "editor_not_open"),
        (json!({ "changes": "p2" }), "editor_reply_malformed"),
    ] {
        assert_eq!(answer(&page, &reply), Err(code.to_owned()));
    }
}

#[test]
fn a_question_about_a_remote_is_told_whole_and_answered_by_its_id() {
    let page = action(json!("page"));
    let push = json!({
        "id": "0123456789abcdef0123456789abcdef",
        "fresh": true,
        "asked": {
            "project": "p", "server": "far.invalid", "address": "ssh://git@far.invalid/x",
            "push": {
                "branch": "main", "commit": "a", "subject": "s",
                "change": { "commits": 1, "new": false, "lost": 0 },
            },
        },
    });
    let told = json!({ "changes": false, "push": push });
    assert_eq!(answer(&page, &told), Ok(told.clone()));
    for part in ["/push/asked/push/change", "/push/asked/push"] {
        let mut told = told.clone();
        *told.pointer_mut(part).unwrap() = Value::Null;
        assert_eq!(answer(&page, &told), Ok(told.clone()), "{part}");
        let (within, name) = part.rsplit_once('/').unwrap();
        let within = told.pointer_mut(within).unwrap().as_object_mut();
        within.unwrap().remove(name);
        let refused = answer(&page, &told);
        assert_eq!(refused, Err("editor_reply_malformed".to_owned()), "{part}");
    }
    for (field, value) in [
        ("id", json!("x")),
        ("fresh", json!(1)),
        ("asked", json!({ "address": "x" })),
    ] {
        let mut told = told.clone();
        told["push"][field] = value;
        let refused = answer(&page, &told);
        assert_eq!(refused, Err("editor_reply_malformed".to_owned()), "{field}");
    }
    let yes = action(json!({ "push": { "id": push["id"], "approve": true } }));
    let (phase, body) = request(&yes, "p1").unwrap().unwrap();
    assert_eq!(phase, Phase::Act);
    let wanted = json!({ "do": "push", "project": "p1", "id": push["id"], "approve": true });
    assert_eq!(body, wanted);
    let done = json!({ "answered": true });
    assert_eq!(answer(&yes, &done), Ok(done.clone()));
    let gone = json!({ "refused": "editor_push_gone" });
    assert_eq!(answer(&yes, &gone), Err("editor_push_gone".to_owned()));
    let odd = action(json!({ "push": { "id": "\"", "approve": true } }));
    assert!(request(&odd, "p1").is_err());
}

#[test]
fn a_file_is_shown_by_its_plain_path_and_an_agent_by_its_name() {
    let shown = action(json!({ "reveal": { "path": "src/a.ts", "agent": "a1", "line": 4 } }));
    let (phase, body) = request(&shown, "p1").unwrap().unwrap();
    assert_eq!(phase, Phase::Act);
    assert_eq!(
        body,
        json!({ "do": "reveal", "project": "p1", "agent": "a1", "path": "src/a.ts", "line": 4 })
    );
    assert_eq!(
        answer(&shown, &json!({ "shown": true })),
        Ok(json!({ "shown": true }))
    );
    for forged in [
        json!({ "reveal": { "path": "a\nb" } }),
        json!({ "reveal": { "path": "" } }),
        json!({ "reveal": { "path": "a".repeat(4097) } }),
        json!({ "reveal": { "path": "a", "agent": "../x" } }),
    ] {
        assert_eq!(
            request(&action(forged.clone()), "p1").err().as_deref(),
            Some("editor_path_invalid"),
            "{forged}"
        );
    }
}
