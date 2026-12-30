use super::words::ACTIONS;
use super::{ASKS_MAX, Folder, KEY_BYTES_MAX, PUT_KEY, Phase, SERVER_KEY, Session};
use crate::block_on;
use crate::session::tests::{Reply, Stub};
use crate::session::{State, Timing};
use kernel_plugin_host::generated::permissions::CONFIRMED;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

/// A length past anything the sheet once cut.
const LONG: usize = 4_000;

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
        assert_eq!(answer["ask"]["action"], "Remove a project from CrazyAgent");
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
        let done = session.settle(ticket, true, None).await;
        assert_eq!(done["reply"]["ok"], 1, "{done}");
        assert!(
            !done.to_string().contains(&"7".repeat(64)),
            "the token stays in the shell"
        );
        let seen = stub.seen.lock().unwrap().clone();
        let calls: Vec<_> = seen
            .iter()
            .filter(|request| request["capability"] == "projects.remove" && request["op"] == "call")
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
        let again = session.settle(ticket, true, None).await;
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
        assert!(session.awaits(ticket));
        let declined = session.settle(ticket, false, None).await;
        assert_eq!(declined["reply"]["refused"]["code"], "owner_declined");
        assert!(!session.awaits(ticket));
        let ticket = remove(&session).await["ask"]["ticket"].as_u64().unwrap();
        session.close("projects-ui", true).await;
        assert!(!session.awaits(ticket));
        let released = session.settle(ticket, true, None).await;
        assert_eq!(released["reply"]["refused"]["code"], "owner_ask_gone");
        assert_eq!(stub.count("confirm"), 0);
        let seen = stub.seen.lock().unwrap();
        let removals = seen
            .iter()
            .filter(|request| request["capability"] == "projects.remove");
        assert_eq!(removals.count(), 2);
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

#[test]
fn a_typed_folder_is_kept_only_for_a_folder_ask_and_only_as_a_full_path() {
    block_on(async {
        let stub = Stub::start(|_| Reply::Usual).await;
        let session = stub.session();
        let answer = ask_of(&session, "owner.set_projects_folder", json!({})).await;
        let ticket = answer["ask"]["ticket"].as_u64().unwrap();
        for typed in ["projects", "", "/tmp/a\nb"] {
            let kept = session.type_folder(ticket, typed);
            assert_eq!(kept["failed"], "folder_path_invalid", "{typed:?}");
        }
        assert_eq!(
            session.type_folder(ticket, "/tmp/here")["path"],
            "/tmp/here"
        );
        let named = json!({ "name": "site" });
        let answer = ask_of(&session, "owner.new_project_folder", named).await;
        let other = answer["ask"]["ticket"].as_u64().unwrap();
        let kept = session.type_folder(other, "/tmp/here");
        assert_eq!(kept["failed"], "owner_ask_gone");
    });
}

const WANTS_KEY: &str = r#"{"refusal":{"kind":"rejected","code":"secret_owner_entry_missing"},"ask":{"plugin":"model-access","hosts":["openrouter.ai"]}}"#;

#[test]
fn a_typed_key_goes_once_on_its_own_request_and_comes_back_nowhere() {
    block_on(async {
        let stub = Stub::start(|request| match request["op"].as_str() {
            Some("call") => Reply::Say(WANTS_KEY),
            _ => Reply::Usual,
        })
        .await;
        let session = stub.session();
        let input = json!({ "draft": {} });
        let answer = session
            .call("models-ui", Phase::Act, "model.add", &input)
            .await;
        assert_eq!(answer["ask"]["kind"], "secret");
        assert_eq!(answer["ask"]["asker"], "model-access");
        assert_eq!(answer["ask"]["hosts"], json!(["openrouter.ai"]));
        let ticket = answer["ask"]["ticket"].as_u64().unwrap();
        let key = Zeroizing::new("sk\"canary".to_owned());
        let done = session.settle(ticket, true, Some(key)).await;
        assert!(!done.to_string().contains("canary"), "{done}");
        let seen = stub.seen.lock().unwrap().clone();
        let paste = seen
            .iter()
            .find(|request| request["op"] == "paste")
            .unwrap();
        assert_eq!(paste["secret"], "736b2263616e617279");
        assert_eq!(paste["plugin"], "model-access");
        assert_eq!(paste["hosts"], json!(["openrouter.ai"]));
        assert_eq!(paste["input"], seen[2]["input"]);
        let carried = seen
            .iter()
            .filter(|request| request.get("secret").is_some());
        assert_eq!(carried.count(), 1);
    });
}

#[test]
fn a_servers_key_is_asked_for_with_the_server_the_name_and_who_can_read_it() {
    block_on(async {
        let stub = Stub::start(|request| match request["op"].as_str() {
            Some("call") => Reply::Say(
                r#"{"refusal":{"kind":"rejected","code":"secret_owner_entry_missing"},"ask":{"plugin":"mcp","hosts":["mcp-server:docs"]}}"#,
            ),
            _ => Reply::Usual,
        })
        .await;
        let input = json!({ "id": "docs", "name": "API_KEY", "reaches": "/bin/docs serve" });
        let answer = stub
            .session()
            .call("mcp-ui", Phase::Act, "mcp.save_secret", &input)
            .await;
        let ask = &answer["ask"];
        assert_eq!(ask["kind"], "secret");
        assert_eq!(ask["action"], "Save a key for an MCP server");
        let words = ask["words"].as_str().unwrap();
        assert!(
            words.contains("can be read by the agents") && words.contains("agents never see it"),
            "{ask}"
        );
        assert_eq!(
            ask["rows"],
            json!([
                ["Built-in plugin", "mcp"],
                ["Server", "docs"],
                ["Key name", "API_KEY"],
                ["Command or address", "/bin/docs serve"]
            ])
        );
        assert_eq!(ask["open"], false);
    });
}

#[test]
fn an_empty_or_long_key_sends_nothing() {
    block_on(async {
        let stub = Stub::start(|request| match request["op"].as_str() {
            Some("call") => Reply::Say(WANTS_KEY),
            _ => Reply::Usual,
        })
        .await;
        let session = stub.session();
        for key in [String::new(), "k".repeat(KEY_BYTES_MAX + 1)] {
            let answer = session
                .call("models-ui", Phase::Act, "model.add", &json!({}))
                .await;
            let ticket = answer["ask"]["ticket"].as_u64().unwrap();
            let done = session
                .settle(ticket, true, Some(Zeroizing::new(key)))
                .await;
            assert_eq!(done["reply"]["refused"]["code"], "owner_key_invalid");
        }
        assert_eq!(stub.count("paste"), 0);
    });
}

fn folders(request: &Value) -> Reply {
    match request["op"].as_str() {
        Some("pick") if request["picking"] == "move_home" => Reply::Say(r#"{"pick":"981"}"#),
        Some("pick") if request["picking"] == "keep_folder" => {
            Reply::Say(r#"{"done":true,"folder":"f","left_out":[".env"],"left_out_count":1}"#)
        }
        Some("pick") => Reply::Say(r#"{"done":true}"#),
        Some("confirm") => Reply::Text(format!(r#"{{"confirm":"{}"}}"#, "7".repeat(64))),
        _ => Reply::Usual,
    }
}

fn picking(stub: &Stub) -> Session {
    stub.session()
        .with_picker(Arc::new(|_| Ok(Some("/picked".to_owned()))))
}

async fn ask_of(session: &Session, capability: &str, input: Value) -> Value {
    session
        .call("projects-ui", Phase::Act, capability, &input)
        .await
}

#[test]
fn a_home_move_sends_only_the_owners_folder_and_the_pick_it_was_given() {
    block_on(async {
        let stub = Stub::start(folders).await;
        let session = picking(&stub);
        let input = json!({ "target": "1" });
        let answer = ask_of(&session, "projects.move_home", input).await;
        assert_eq!(answer["ask"]["kind"], "folder");
        assert_eq!(answer["ask"]["review"], true, "a move is looked at twice");
        assert!(
            stub.seen.lock().unwrap().is_empty(),
            "nothing is sent before the owner"
        );
        let ticket = answer["ask"]["ticket"].as_u64().unwrap();
        assert_eq!(session.choose(ticket).await, json!({ "path": "/picked" }));
        let done = session.settle(ticket, true, None).await;
        assert!(!done["reply"]["ok"].is_null(), "{done}");
        let seen = stub.seen.lock().unwrap().clone();
        let pick = seen.iter().find(|request| request["op"] == "pick").unwrap();
        assert_eq!(pick["value"], "/picked");
        let call = seen.iter().find(|request| request["op"] == "call").unwrap();
        assert_eq!(call["input"], r#"{"target":"981"}"#);
        assert_eq!(call["confirm"], "7".repeat(64));
    });
}

#[test]
fn a_folder_call_without_a_pick_sends_nothing() {
    block_on(async {
        let stub = Stub::start(folders).await;
        let session = picking(&stub);
        let answer = ask_of(&session, "owner.set_projects_folder", json!({})).await;
        assert_eq!(answer["ask"]["review"], false);
        let ticket = answer["ask"]["ticket"].as_u64().unwrap();
        let done = session.settle(ticket, true, None).await;
        assert_eq!(done["reply"]["refused"]["code"], "owner_declined");
        assert!(stub.seen.lock().unwrap().is_empty());
        let named = json!({ "name": "app" });
        let answer = ask_of(&session, "owner.new_project_folder", named).await;
        assert_eq!(answer["ask"]["kind"], "confirm");
        assert_eq!(answer["ask"]["rows"], json!([["Folder name", "app"]]));
        let ticket = answer["ask"]["ticket"].as_u64().unwrap();
        let done = session.settle(ticket, true, None).await;
        assert_eq!(done["reply"]["ok"], json!({}));
        assert_eq!(stub.count("pick"), 1);
    });
}

#[test]
fn the_demo_folder_is_asked_by_name_and_sends_no_path_and_no_content() {
    block_on(async {
        let stub = Stub::start(folders).await;
        let session = picking(&stub);
        let answer = ask_of(
            &session,
            "owner.new_demo_folder",
            json!({ "name": "other" }),
        )
        .await;
        assert_eq!(
            answer["ask"]["rows"],
            json!([["Folder name", "CrazyAgent demo"]])
        );
        let ticket = answer["ask"]["ticket"].as_u64().unwrap();
        session.settle(ticket, true, None).await;
        let seen = stub.seen.lock().unwrap();
        let pick = seen.iter().find(|request| request["op"] == "pick").unwrap();
        assert_eq!(pick["picking"], "new_demo_folder");
        assert_eq!(pick["value"], "");
    });
}

#[test]
fn a_kept_folder_is_the_dialogs_pick_and_never_a_path_a_page_names() {
    block_on(async {
        let stub = Stub::start(folders).await;
        let session = picking(&stub);
        for named in [json!({}), json!({ "for": "skill", "path": "/etc" })] {
            let answer = ask_of(&session, "owner.keep_folder", named).await;
            assert_eq!(answer["reply"]["refused"]["code"], "sdk_input_invalid");
        }
        let answer = ask_of(&session, "owner.keep_folder", json!({ "for": "skill" })).await;
        assert_eq!(answer["ask"]["kind"], "folder");
        assert!(stub.seen.lock().unwrap().is_empty());
        let ticket = answer["ask"]["ticket"].as_u64().unwrap();
        assert_eq!(session.choose(ticket).await, json!({ "path": "/picked" }));
        let kept = session.settle(ticket, true, None).await;
        let named = json!({ "folder": "f", "left_out": [".env"], "left_out_count": 1 });
        assert_eq!(kept["reply"]["ok"], named);
        let seen = stub.seen.lock().unwrap().clone();
        let pick = seen.iter().find(|request| request["op"] == "pick").unwrap();
        assert_eq!(pick["picking"], "keep_folder");
        assert_eq!(pick["value"], r#"["skill","/picked"]"#);
        assert!(seen.iter().all(|request| request["op"] != "call"));
    });
}

#[test]
fn a_release_that_arrives_late_leaves_the_new_pages_session_alone() {
    block_on(async {
        let stub = Stub::start(|_| Reply::Usual).await;
        let session = stub.session();
        let input = json!({});
        let read = || session.call("usage", Phase::Render, "usage.read", &input);
        assert!(session.admit("usage", 0).await);
        read().await;
        assert!(session.admit("usage", 1).await, "the new page calls first");
        read().await;
        session.release("usage", 0).await;
        read().await;
        assert_eq!(stub.count("close"), 1, "only the old page's session closed");
        assert_eq!(stub.count("open"), 2);
        assert!(
            !session.admit("usage", 0).await,
            "the old page stays closed"
        );
        session.release("usage", 1).await;
        assert_eq!(stub.count("close"), 2);
    });
}

#[test]
fn the_ask_for_full_access_shows_the_owner_the_warning_first() {
    block_on(async {
        let stub = Stub::start(confirming).await;
        let session = stub.session();
        let warning = "Agents run with your user's permissions: they can read your keys and change any file. Processes an agent starts outside its terminal can keep running after it stops. They can also act as you in CrazyAgent, such as asking or answering questions in another agent's name.";
        let input = json!({
            "access_warning": warning, "project": "one", "policy": r#"{"access":"full"}"#,
            "read_paths": [], "hidden_paths": [], "version": "0",
        });
        let answer = ask_of(&session, "project_policy.save_full_access", input).await;
        let detail = answer["ask"]["detail"].as_str().expect("a detail");
        assert!(
            detail.starts_with(&format!("{{\n  \"access_warning\": \"{warning}\",")),
            "{detail}"
        );
        assert_eq!(
            answer["ask"]["action"],
            "Give this project's agents Full access, with no sandbox"
        );
    });
}

#[test]
fn the_sheet_for_an_engine_restart_names_the_running_work_that_ends() {
    let told = [
        (
            r#"{"agents":4,"work":{"agents":2,"copies":1,"landings":1},"uncounted":false}"#,
            "2 agents, 1 folder copy, 1 change set being landed",
        ),
        (r#"{"agents":0,"work":{},"uncounted":false}"#, "None"),
        (
            r#"{"agents":2,"work":{"moves":1},"uncounted":true}"#,
            "1 folder move, and work that could not be counted",
        ),
        (
            r#"{"agents":1,"work":{},"uncounted":true}"#,
            "Unknown. The engine could not count it.",
        ),
        (
            r#"{"agents":3,"work":{"a_new_kind":3},"uncounted":false}"#,
            "3 other pieces of work",
        ),
        (r#"{"version":"2.5.0","agents":2}"#, "2 pieces of work"),
        ("{}", "Unknown. The engine did not say."),
    ];
    for (reply, row) in told {
        block_on(async {
            let stub = Stub::start(move |request| match request["op"].as_str() {
                Some("version") => Reply::Say(reply),
                _ => confirming(request),
            })
            .await;
            let session = stub.session();
            let answer = ask_of(&session, "update.restart_engine", json!({})).await;
            assert_eq!(
                answer["ask"]["rows"],
                json!([["Running work that ends", row]]),
                "{reply}"
            );
        });
    }
}

/// Every capability the shell can raise a sheet for.
fn askable() -> BTreeSet<&'static str> {
    let folders = [
        Folder::SetHome,
        Folder::New,
        Folder::NewDemo,
        Folder::MoveHome,
        Folder::CopyIn,
        Folder::KeepPlace,
        Folder::Trash,
        Folder::KeepCopy,
        Folder::MoveProject,
        Folder::CopyProject,
        Folder::FindProject,
    ]
    .map(|folder| {
        let name = match folder {
            Folder::SetHome => "owner.set_projects_folder",
            Folder::New => "owner.new_project_folder",
            Folder::NewDemo => "owner.new_demo_folder",
            Folder::MoveHome => "projects.move_home",
            Folder::CopyIn => "owner.copy_folder_in",
            Folder::KeepPlace => "owner.add_folder_in_place",
            Folder::Trash => "owner.trash_project",
            Folder::KeepCopy => "owner.keep_folder",
            Folder::MoveProject => "owner.move_project",
            Folder::CopyProject => "owner.copy_project",
            Folder::FindProject => "owner.choose_project_folder",
            Folder::UseProject => unreachable!("no page asks for it"),
        };
        assert_eq!(Folder::of(name), Some(folder));
        name
    });
    let others = CONFIRMED.iter().copied().chain([PUT_KEY, SERVER_KEY]);
    others.chain(folders).collect()
}

#[test]
fn the_sheet_for_a_clone_names_the_repository() {
    let row = ACTIONS
        .iter()
        .find(|row| row.capability == "github.clone")
        .expect("a clone has words");
    assert_eq!(row.action, "Clone a GitHub repository");
    assert_eq!(row.fields, &[("full_name", "Repository")]);
}

#[test]
fn the_sheet_for_a_publish_names_the_account_the_repository_and_what_is_sent() {
    block_on(async {
        let input = json!({
            "project": "p1", "account": "octo", "full_name": "octo/shop", "is_private": false,
            "description": "", "docs": false, "sends": "3 commits of main",
            "older": [".crazyagent/state"], "older_count": 1, "lines": ".env*\n*.pem",
        });
        let ask = asked("github.publish_approve", input).await;
        let change = ask["words"].as_str().expect("what it changes");
        assert!(change.ends_with("are turned on, and the others are turned off."));
        let rows = ask["rows"].as_array().expect("rows");
        for row in [
            json!(["Project", "Shop"]),
            json!(["GitHub account", "octo"]),
            json!(["Repository", "octo/shop"]),
            json!(["Visibility", "Public"]),
            json!(["What is sent", "3 commits of main"]),
            json!(["Also send the docs folder", "No"]),
            json!([
                "App files that only older commits hold",
                ".crazyagent/state"
            ]),
            json!(["Ignore lines", ".env*\n*.pem"]),
        ] {
            assert!(rows.contains(&row), "{row} in {rows:?}");
        }
        let input = json!({ "project": "p1", "rule": "block_force_push", "on": false });
        let ask = asked("github.set_rule", input).await;
        assert_eq!(
            ask["rows"],
            json!([
                ["Project", "Shop"],
                ["Rule", "block_force_push"],
                ["Change", "Turn off"]
            ])
        );
    });
}

#[test]
fn every_action_that_reaches_the_sheet_has_words_of_its_own() {
    let rows: BTreeSet<_> = ACTIONS.iter().map(|row| row.capability).collect();
    assert_eq!(rows, askable());
    assert_eq!(ACTIONS.len(), rows.len(), "one row per action");
    let titles: BTreeSet<_> = ACTIONS.iter().map(|row| row.action).collect();
    assert_eq!(titles.len(), ACTIONS.len(), "no two actions share a title");
    for row in ACTIONS {
        for part in [row.action, row.change] {
            assert!(!part.is_empty(), "{}", row.capability);
            assert!(!part.contains(row.capability), "{part}");
            assert!(!part.contains('_'), "no verb name: {part}");
        }
    }
}

fn naming(request: &Value) -> Reply {
    let capability = request["capability"].as_str().unwrap_or_default();
    match (request["op"].as_str(), capability) {
        (Some("call"), "projects.list") if !request["input"].to_string().contains(":32}") => {
            Reply::Say(r#"{"refusal":{"kind":"rejected","code":"owner_page_limit"}}"#)
        }
        (Some("call"), "projects.list") => {
            Reply::Say(r#"{"output":{"items":[{"id":"p1","name":"Shop"}],"more":false}}"#)
        }
        (Some("call"), "model.profile") if request["input"].to_string().contains('3') => {
            Reply::Say(r#"{"output":{"account":"3","name":"Home","provider_name":"ChatGPT"}}"#)
        }
        (Some("call"), "model.resets") => {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
            let used = json!({
                "account": "4", "count": 1, "state": "settled", "outcome": "reset",
                "origin": "auto", "settled_ms": now.as_millis().to_string()
            });
            let items = json!([{"account":"3","count":2}, {"account":"9","count":null}, used]);
            Reply::Text(json!({ "output": { "items": items } }).to_string())
        }
        (Some("call"), "model.profile") => {
            Reply::Say(r#"{"refusal":{"kind":"rejected","code":"account_not_found"}}"#)
        }
        (Some("call"), "agent_desk.list") => {
            Reply::Say(r#"{"output":{"items":[{"id":"a1","task":"Fix the cart"}],"more":false}}"#)
        }
        (Some("call"), "agent_desk.diff") => Reply::Say(
            r#"{"output":{"total":65,"cut":true,"tree":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","large":{"branch":"main","links":9,"first_links":[{"path":"keys","leads_to":"../../outside"},{"path":"odd","leads_to":null}],"programs":1,"first_programs":["run.sh"],"submodules":0,"first_submodules":[]}}}"#,
        ),
        (Some("call"), "questions.list") => Reply::Say(
            r#"{"output":{"items":[{"id":"7","question":"Which db?","options":["SQLite","Postgres"]}],"next":null}}"#,
        ),
        _ => confirming(request),
    }
}

async fn asked(capability: &str, input: Value) -> Value {
    let stub = Stub::start(naming).await;
    let session = stub.session();
    let answer = session
        .call("agents-ui", Phase::Act, capability, &input)
        .await;
    answer["ask"].clone()
}

#[test]
fn the_sheet_names_the_project_the_host_holds_and_never_the_id_alone() {
    block_on(async {
        let ask = asked("projects.remove", json!({ "project": "p1" })).await;
        assert_eq!(ask["rows"], json!([["Project", "Shop"]]));
        let ask = asked("agent_desk.discard", json!({ "id": "a1" })).await;
        assert_eq!(
            ask["rows"],
            json!([["Project", "Shop"], ["Agent's task", "Fix the cart"]])
        );
        let words = ask["words"].as_str().expect("what it changes");
        for part in [".env", "Not kept", "npm packages", "64 MB"] {
            assert!(words.contains(part), "{part}: {words}");
        }
        let files = ["logs/ (no permission to open or move it)", "and 3 more"];
        let input = json!({ "id": "a1", "tree": "a".repeat(40), "files": files });
        let ask = asked("agent_desk.discard_without", input).await;
        assert_eq!(ask["rows"][1], json!(["Agent's task", "Fix the cart"]));
        assert_eq!(ask["rows"][2][0], "Lost for good");
        for file in files {
            assert!(ask["rows"].to_string().contains(file), "{ask}");
        }
        let words = ask["words"].as_str().expect("what it changes");
        assert!(words.contains("cannot come back"), "{words}");
        let ask = asked("agent_desk.discard", json!({ "id": "a9" })).await;
        assert_eq!(ask["rows"], json!([["Agent", "a9"]]));
        let input = json!({ "id": "a1", "tree": "a".repeat(40), "message": "Add data" });
        let ask = asked("agent_desk.accept_unshown", input).await;
        assert_eq!(
            ask["rows"],
            json!([
                ["Project", "Shop"],
                ["Agent's task", "Fix the cart"],
                ["Goes to the branch", "main"],
                ["Changed files", "65"],
                ["Links", "9, of which 2 are named here"],
                ["Link", "keys leads to ../../outside"],
                ["Link", "odd, and where it leads could not be read"],
                ["Programs", "1"],
                ["Program", "run.sh"],
                ["Submodules", "None"],
                ["Commit message", "Add data"]
            ])
        );
        assert!(!ask.to_string().contains("You have"));
        let words = "They are no longer the ones you read. Nothing will be accepted";
        let input = json!({ "id": "a1", "tree": "b".repeat(40), "message": "Add data" });
        let ask = asked("agent_desk.accept_unshown", input).await;
        assert_eq!(ask["rows"][2], json!(["Changed files", words]));
        assert_eq!(ask["rows"][3], json!(["Commit message", "Add data"]));
        let input = json!({ "id": "7", "version": "1", "picks": [1], "comment": null });
        let ask = asked("questions.answer", input).await;
        assert_eq!(
            ask["rows"],
            json!([
                ["Project", "Shop"],
                ["Question", "Which db?"],
                ["Chosen answer", "Postgres"]
            ])
        );
        let input = json!({ "project": "p1", "policy": r#"{"access":"full"}"#, "read_paths": [], "hidden_paths": ["/a"], "version": "0" });
        let ask = asked("project_policy.save", input).await;
        assert_eq!(ask["rows"][0], json!(["Project", "Shop"]));
        assert_eq!(ask["rows"][1], json!(["Access", "Full access"]));
    });
}

#[test]
fn the_sheet_for_a_large_change_waits_while_the_host_still_reads_it() {
    block_on(async {
        let asks = AtomicUsize::new(0);
        let stub = Stub::start(move |request| {
            let reads = request["capability"] == "agent_desk.diff";
            if reads && asks.fetch_add(1, Ordering::SeqCst) < 2 {
                return Reply::Say(
                    r#"{"refusal":{"kind":"failed","code":"agents_changes_reading"}}"#,
                );
            }
            naming(request)
        })
        .await;
        let input = json!({ "id": "a1", "tree": "a".repeat(40), "message": "Add data" });
        let answer = ask_of(&stub.session(), "agent_desk.accept_unshown", input).await;
        let rows = &answer["ask"]["rows"];
        assert_eq!(rows[2], json!(["Goes to the branch", "main"]), "{rows}");
        assert_eq!(rows[3], json!(["Changed files", "65"]));
    });
}

#[test]
fn text_a_page_supplies_reaches_the_sheet_whole() {
    block_on(async {
        let message = format!("a\nConfirm\u{202e}b\u{7}{}", "x".repeat(LONG));
        let input = json!({ "project": "p1", "message": message.as_str() });
        let ask = asked("agent_desk.commit_owner_files", input).await;
        let shown = format!("a\nConfirm\\u202eb\\u0007{}", "x".repeat(LONG));
        assert_eq!(ask["rows"][1], json!(["Commit message", shown]));
        assert_eq!(ask["open"], false);
        assert_eq!(ask["action"], "Commit your own changed files");
    });
}

#[test]
fn the_essential_lock_reads_the_way_it_acts() {
    block_on(async {
        for (on, words) in [(true, "Allowed"), (false, "Not allowed")] {
            let ask = asked("app_settings.unlock_essential", json!({ "on": on })).await;
            assert_eq!(ask["rows"], json!([["Turning them off", words]]));
        }
    });
}

#[test]
fn the_sheet_for_a_free_reset_names_the_account_and_what_is_used() {
    block_on(async {
        let ask = asked("model.spend_reset", json!({ "account": "3" })).await;
        assert_eq!(ask["action"], "Use a free reset");
        let words = ask["words"].as_str().expect("what it changes");
        assert!(words.ends_with("This can't be undone."), "{words}");
        assert_eq!(
            ask["rows"],
            json!([
                ["Account", "Home (ChatGPT)"],
                ["What is used", "1 free reset of the 2 this account holds"]
            ])
        );
        let ask = asked("model.spend_reset", json!({ "account": "4" })).await;
        let lately =
            "CrazyAgent used one on its own less than a minute ago. This would be a second one";
        assert_eq!(ask["rows"][2], json!(["Just used", lately]));
        let ask = asked("model.spend_reset", json!({ "account": "9" })).await;
        assert_eq!(
            ask["rows"],
            json!([
                ["Account", "Account number 9"],
                [
                    "What is used",
                    "1 free reset. How many it holds is not known"
                ]
            ])
        );
        for (field, value, setting, to) in [
            (
                "spend_confirm",
                "one_click",
                "Spend confirmation",
                "One click",
            ),
            (
                "all_limited",
                "auto_spend",
                "When every pool account is limited",
                "Spend on its own",
            ),
        ] {
            let input = json!({ "field": field, "value": value });
            let ask = asked("model.allow_spend", input).await;
            assert_eq!(
                ask["rows"],
                json!([["Setting", setting], ["New value", to]])
            );
        }
    });
}

#[test]
fn the_sheet_for_a_free_reset_says_when_one_was_used_within_the_hour() {
    let used = |changed: Value| {
        let mut item = json!({
            "account": "3", "count": 2, "state": "settled", "outcome": "reset",
            "origin": "auto", "settled_ms": "1000000"
        });
        for (key, value) in changed.as_object().unwrap() {
            item[key] = value.clone();
        }
        super::words::used_lately(&item, 1_000_000 + 5 * 60_000)
    };
    let own = "CrazyAgent used one on its own 5 minutes ago. This would be a second one";
    assert_eq!(used(json!({})).as_deref(), Some(own));
    assert_eq!(
        used(json!({ "origin": "confirmed" })).as_deref(),
        Some("You used one 5 minutes ago. This would be a second one")
    );
    assert_eq!(
        used(json!({ "settled_ms": "1240000" })).as_deref(),
        Some("CrazyAgent used one on its own 1 minute ago. This would be a second one")
    );
    for other in [
        json!({ "outcome": "usage_rate_limited" }),
        json!({ "state": "unknown", "outcome": null }),
        json!({ "settled_ms": null }),
    ] {
        assert_eq!(used(other.clone()), None, "{other}");
    }
    let item = json!({ "state": "settled", "outcome": "reset", "settled_ms": "1000000" });
    assert_eq!(
        super::words::used_lately(&item, 1_000_000 + 61 * 60_000),
        None
    );
}

#[test]
fn a_folder_sheet_keeps_the_whole_name_and_path() {
    block_on(async {
        let long = format!("/home/{}/shop", "d".repeat(LONG));
        let planned = format!(r#"{{"path":"{long}"}}"#);
        let stub = Stub::start(move |request| match request["op"].as_str() {
            Some("pick") => Reply::Text(planned.clone()),
            _ => Reply::Usual,
        })
        .await;
        let session = stub.session();
        let trash = ask_of(&session, "owner.trash_project", json!({ "project": "p1" })).await;
        assert_eq!(trash["ask"]["detail"], long);
        let named = json!({ "name": "a\u{202e}b" });
        let new = ask_of(&session, "owner.new_project_folder", named).await;
        assert_eq!(new["ask"]["detail"], "a\\u202eb");
        assert_eq!(new["ask"]["rows"], json!([["Folder name", "a\\u202eb"]]));
    });
}

#[test]
fn a_project_move_sheet_shows_both_paths_from_the_host_and_takes_none_from_the_page() {
    block_on(async {
        let planned = r#"{"source":"/Users/a/code/shop","target":"/Users/a/CrazyAgent/shop",
            "can_move":true,"can_copy":true,"linked":false,"worktrees":2}"#;
        let stub = Stub::start(move |request| match request["op"].as_str() {
            Some("pick") => Reply::Text(planned.to_owned()),
            _ => Reply::Usual,
        })
        .await;
        let session = stub.session();
        for capability in ["owner.move_project", "owner.copy_project"] {
            for named in [
                json!({ "project": "p1", "path": "/etc" }),
                json!({ "project": "p1", "source": "/etc" }),
                json!({ "path": "/etc" }),
            ] {
                let reply = ask_of(&session, capability, named).await;
                assert_eq!(reply["reply"]["refused"]["code"], "sdk_input_invalid");
            }
        }
        assert_eq!(stub.count("pick"), 0);
        let moving = ask_of(&session, "owner.move_project", json!({ "project": "p1" })).await;
        assert_eq!(
            moving["ask"]["action"],
            "Move this project into your projects folder"
        );
        assert_eq!(
            moving["ask"]["rows"],
            json!([
                ["From", "/Users/a/code/shop"],
                ["To", "/Users/a/CrazyAgent/shop"],
                [
                    "Old place",
                    "Anything that points at the old place (terminals, editors, scripts, shortcuts) stops working."
                ],
                [
                    "Worktrees",
                    "2 git worktrees of this project outside its folder stop working until you run git worktree repair in each."
                ],
            ])
        );
        let copying = ask_of(&session, "owner.copy_project", json!({ "project": "p1" })).await;
        assert_eq!(
            copying["ask"]["action"],
            "Copy this project into your projects folder"
        );
        assert_eq!(
            copying["ask"]["rows"],
            json!([
                ["From", "/Users/a/code/shop"],
                ["To", "/Users/a/CrazyAgent/shop"],
                [
                    "Old folder",
                    "The copy becomes the project. The old folder stays where it is."
                ],
                [
                    "Worktrees",
                    "2 git worktrees of this project outside its folder stay linked to the old folder."
                ],
            ])
        );
    });
}

#[test]
fn a_submodule_is_told_what_a_move_breaks_and_is_never_called_a_worktree() {
    block_on(async {
        let planned = r#"{"source":"/Users/a/code/shop","target":"/Users/a/CrazyAgent/shop",
            "can_move":true,"can_copy":false,"linked":false,"submodule":true,"worktrees":0}"#;
        let stub = Stub::start(move |request| match request["op"].as_str() {
            Some("pick") => Reply::Text(planned.to_owned()),
            _ => Reply::Usual,
        })
        .await;
        let session = stub.session();
        let input = json!({ "project": "p1" });
        let moving = ask_of(&session, "owner.move_project", input.clone()).await;
        let rows = moving["ask"]["rows"].to_string();
        assert!(rows.contains("Git submodule"), "{rows}");
        assert!(!rows.contains("worktree"), "{rows}");
        let copying = ask_of(&session, "owner.copy_project", input).await;
        assert_eq!(
            copying["reply"]["refused"]["code"],
            "home_copy_linked_checkout"
        );
    });
}

#[test]
fn a_project_that_cannot_be_moved_says_so_before_any_sheet() {
    block_on(async {
        let planned = r#"{"source":"/Volumes/x/shop","target":"/Users/a/CrazyAgent/shop",
            "can_move":false,"can_copy":true,"linked":false,"worktrees":0}"#;
        let stub = Stub::start(move |request| match request["op"].as_str() {
            Some("pick") => Reply::Text(planned.to_owned()),
            _ => Reply::Usual,
        })
        .await;
        let session = stub.session();
        let moving = ask_of(&session, "owner.move_project", json!({ "project": "p1" })).await;
        assert_eq!(
            moving["reply"]["refused"]["code"],
            "projects_move_cross_volume"
        );
        assert!(moving["ask"].is_null());
    });
}

#[test]
fn a_read_made_for_the_words_leaves_that_screens_session_usable() {
    block_on(async {
        let stub = Stub::start(naming).await;
        let session = stub.session();
        let input = json!({ "id": "a1" });
        session
            .call("changes-ui", Phase::Act, "agent_desk.discard", &input)
            .await;
        assert!(session.admit("agents-ui", 0).await);
        session.close("agents-ui", true).await;
        assert_eq!(stub.count("close"), 1);
    });
}

#[test]
fn an_outside_plugin_is_called_one() {
    block_on(async {
        let input = json!({ "id": "helper", "sha256": "ab" });
        let ask = asked("app_settings.trust_plugin", input).await;
        assert_eq!(
            ask["rows"],
            json!([["Outside plugin", "helper"], ["Fingerprint", "ab"]])
        );
        let input = json!({ "id": "github", "on": false, "stop_runs": true });
        let ask = asked("app_settings.switch_plugin", input).await;
        assert_eq!(
            ask["rows"],
            json!([
                ["Built-in plugin", "github"],
                ["Change", "Turn off"],
                ["Running work", "Stop it"]
            ])
        );
    });
}

fn full_access(policy: &str) -> Value {
    json!({
        "access_warning": "Agents can do anything you can.", "project": "p1", "policy": policy,
        "read_paths": ["/data", "/more"], "hidden_paths": [], "version": 3,
    })
}

const EVERY_PART: &str = r#"{"access":"full","toolchains":[{"toolchain":"node","allowed":false}],"ide_git_hooks":true,"network":"https","tool_cache":"per_agent","home_caches":"keep","ide_agent_files":"read_only","apply_changes":"next_start","grants":[{"kind":"socket","path":"/tmp/a_b.sock"},{"kind":"port","port":5432},{"kind":"temp_folder"}],"shared_folders":{"scope":"chosen","access":"read_write","chosen":["my_data"],"secrets":["app/.env"]}}"#;

#[test]
fn the_sheet_for_hooks_shows_every_event_and_command_whole() {
    block_on(async {
        let long = format!("{} end", "x".repeat(4000));
        let mut input = json!({ "project": null, "folder": "f".repeat(64), "name": "guard", "hooks": [
            { "event": "PreToolUse", "matcher": "Bash|Edit", "command": long, "timeout": 5 },
            { "event": "Stop", "matcher": null, "command": "true\nrm x", "timeout": null },
        ] });
        let ask = asked("packs.add_hooks", input.clone()).await;
        assert_eq!(ask["action"], "Approve hooks");
        assert_eq!(
            ask["rows"],
            json!([
                ["Hooks of", "guard"],
                ["When", "PreToolUse"],
                ["Matching", "Bash|Edit"],
                ["Runs", long],
                ["Seconds it may take", "5"],
                ["When", "Stop"],
                ["Runs", "true\\u000arm x"],
                ["Fingerprint of the app's copy", "f".repeat(64)],
            ])
        );
        assert_eq!(ask["open"], false);
        input["hooks"][1]["async"] = json!(true);
        let odd = asked("packs.add_hooks", input).await;
        assert_eq!(odd["open"], true, "a field no row names opens what is sent");
    });
}

/// A host that looked at the skills of an import: one a link leads to, one in its own place and
/// two it could not read.
fn looking(request: &Value) -> Reply {
    if request["capability"] != "packs.look_skills" || request["op"] != "call" {
        return naming(request);
    }
    assert_eq!(request["phase"], "act");
    let input: Value = serde_json::from_str(request["input"].as_str().unwrap()).unwrap();
    let skills = input["skills"].as_array().unwrap().iter();
    let seen: Vec<Value> = skills
        .map(|skill| match skill["folder"].as_str().unwrap() {
            "review" => {
                json!({ "digest": "a".repeat(64), "place": "~/dotfiles/review", "problem": null })
            }
            "late" => json!({ "digest": null, "place": null, "problem": "folders_later" }),
            "gone" => json!({ "digest": null, "place": null, "problem": "folders_gone" }),
            _ => json!({ "digest": "b".repeat(64), "place": null, "problem": null }),
        })
        .collect();
    Reply::Text(json!({ "output": seen }).to_string())
}

fn skill(tool: &str, folder: &str, name: &str, says: &str) -> Value {
    json!({ "tool": tool, "folder": folder, "name": name, "description": says })
}

#[test]
fn the_sheet_for_an_import_names_the_project_and_each_skill_with_where_it_really_lies() {
    block_on(async {
        let stub = Stub::start(looking).await;
        let session = stub.session();
        let asked = async |input: &Value| {
            let import = session.call("packs-ui", Phase::Act, "packs.import_skills", input);
            import.await["ask"].clone()
        };
        let long = format!("{} end", "x".repeat(1000));
        let mut input = json!({ "project": null, "skills": [
            skill("claude", "review", "review", &long),
            skill("codex", "old\u{202e}", "deploy", "Deploys."),
            skill("claude", "late", "late", "Is late."),
            skill("claude", "gone", "gone", "Is gone."),
        ] });
        let ask = asked(&input).await;
        assert_eq!(ask["action"], "Import skills");
        let words = ask["words"].as_str().expect("what it changes");
        let unread = "Only the name and description of each skill are shown here. The rest of its files come along unread.";
        assert!(words.contains(unread), "{words}");
        assert_eq!(
            ask["rows"],
            json!([
                ["Project", "Every project"],
                ["Skill", "review"],
                ["From", "Claude Code, folder review"],
                ["Reached by a link to", "~/dotfiles/review"],
                ["Description", long],
                ["Skill", "deploy"],
                ["From", "Codex, folder old\\u202e"],
                ["Description", "Deploys."],
                ["Skill", "late"],
                ["From", "Claude Code, folder late"],
                [
                    "Will not be imported",
                    "There was no time left to look at its files"
                ],
                ["Description", "Is late."],
                ["Skill", "gone"],
                ["From", "Claude Code, folder gone"],
                ["Will not be imported", "Its files could not be read"],
                ["Description", "Is gone."],
            ])
        );
        assert_eq!(ask["open"], false);
        input["project"] = json!("p1");
        assert_eq!(asked(&input).await["rows"][0], json!(["Project", "Shop"]));
        let fields = input.as_object_mut().expect("fields");
        fields.remove("project");
        let every = json!(["Project", "Every project"]);
        assert_eq!(asked(&input).await["rows"][0], every);
        input["skills"][1]["path"] = json!("/etc");
        let odd = asked(&input).await;
        assert_eq!(odd["open"], true, "a field no row names opens what is sent");
    });
}

#[test]
fn an_approved_import_is_bound_to_the_files_the_host_looked_at_whatever_the_page_sent() {
    block_on(async {
        let stub = Stub::start(looking).await;
        let session = stub.session();
        let mut skills = [
            skill("claude", "review", "review", "Reviews."),
            skill("claude", "gone", "gone", "Is gone."),
        ];
        for skill in &mut skills {
            skill["digest"] = json!("c".repeat(64));
        }
        let input = json!({ "project": null, "skills": skills });
        let import = session.call("packs-ui", Phase::Act, "packs.import_skills", &input);
        let ask = import.await["ask"].clone();
        skills[0]["digest"] = json!("a".repeat(64));
        skills[1]["digest"] = Value::Null;
        let bound = json!({ "project": null, "skills": skills });
        let detail = ask["detail"].as_str().expect("what is sent");
        assert_eq!(serde_json::from_str::<Value>(detail).unwrap(), bound);
        let ticket = ask["ticket"].as_u64().expect("a ticket");
        session.settle(ticket, true, None).await;
        let seen = stub.seen.lock().unwrap().clone();
        let sent: Vec<Value> = seen
            .iter()
            .filter(|request| request["op"] == "confirm" || request.get("confirm").is_some())
            .map(|request| serde_json::from_str(request["input"].as_str().unwrap()).unwrap())
            .collect();
        assert_eq!(sent, [bound.clone(), bound]);
    });
}

#[test]
fn an_import_the_host_could_not_look_at_binds_to_nothing_and_says_so() {
    block_on(async {
        let input =
            json!({ "project": null, "skills": [skill("claude", "a", "review", "Reviews.")] });
        let ask = asked("packs.import_skills", input).await;
        let row = json!(["Will not be imported", "Its files could not be read"]);
        assert!(ask["rows"].as_array().expect("rows").contains(&row));
        let sent: Value = serde_json::from_str(ask["detail"].as_str().unwrap()).unwrap();
        assert_eq!(sent["skills"][0]["digest"], Value::Null);
    });
}

#[test]
fn a_policy_is_one_row_for_each_part_and_no_part_is_cut() {
    block_on(async {
        let ask = asked("project_policy.save_full_access", full_access(EVERY_PART)).await;
        assert_eq!(
            ask["rows"],
            json!([
                ["Project", "Shop"],
                ["Access", "Full access"],
                ["Network", "Port 443 only"],
                ["Toolchains agents may use", "Node.js: not allowed"],
                ["IDE git runs the project's hooks", "On"],
                ["Tool cache for uv and pnpm", "One per agent"],
                ["Tool caches in agent homes", "Keep"],
                ["IDE changes in agent folders", "Read only"],
                ["Apply access changes", "At its next start"],
                ["Saved permissions", "Socket /tmp/a_b.sock"],
                ["Saved permissions", "Port 5432 on this computer"],
                ["Saved permissions", "Your temp folder"],
                ["Shared project folders", "Chosen folders"],
                ["Shared folders access", "Read-write"],
                ["Chosen folders", "my_data"],
                ["Secret files agents may read", "app/.env"],
                ["Extra read-only folders", "/data"],
                ["Extra read-only folders", "/more"],
                ["Folders agents can't open", "None"]
            ])
        );
        assert_eq!(ask["words"], "Agents can do anything you can.");
        assert_eq!(ask["open"], false);
    });
}

#[test]
fn a_part_the_policy_leaves_out_shows_what_the_engine_gives_it() {
    block_on(async {
        let input = full_access(r#"{"access":"own_branch","toolchains":[]}"#);
        let ask = asked("project_policy.save_full_access", input).await;
        let rows = ask["rows"].as_array().expect("rows");
        for row in [
            json!(["Network", "Open"]),
            json!(["IDE git runs the project's hooks", "Off"]),
            json!([
                "Tool cache for uv and pnpm",
                "Shared by agents with the same access"
            ]),
            json!(["Tool caches in agent homes", "Clear when access is raised"]),
            json!(["IDE changes in agent folders", "Allow all changes"]),
            json!(["Apply access changes", "When the agent is idle"]),
            json!(["Toolchains agents may use", "Whichever the project uses"]),
            json!(["Saved permissions", "None"]),
            json!(["Shared project folders", "All local folders"]),
            json!(["Shared folders access", "Read-only"]),
        ] {
            assert!(rows.contains(&row), "{row} in {rows:?}");
        }
    });
}

#[test]
fn the_fold_is_open_for_anything_no_row_names() {
    block_on(async {
        let mut extra = full_access(EVERY_PART);
        extra["made_up"] = json!("x");
        let ask = asked("project_policy.save_full_access", extra).await;
        assert_eq!(ask["open"], true);
        for policy in [
            r#"{"access":"full","toolchains":[],"made_up":1}"#,
            r#"{"access":"full","toolchains":[{"toolchain":"rust","allowed":true,"made_up":1}]}"#,
            r#"{"access":"full","toolchains":[],"grants":[{"kind":"port","port":1,"made_up":1}]}"#,
            r#"{"access":"full","toolchains":[],"shared_folders":{"made_up":1}}"#,
            "not a policy",
        ] {
            let ask = asked("project_policy.save_full_access", full_access(policy)).await;
            assert_eq!(ask["open"], true, "{policy}");
        }
        let input = json!({ "project": "p1", "workflow": "planning", "input": "AAAAAA==" });
        assert_eq!(asked("workflow.start", input.clone()).await["open"], false);
        let mut chosen = input;
        chosen["input"] = json!("AQAAAAE=");
        assert_eq!(asked("workflow.start", chosen).await["open"], true);
    });
}

#[test]
fn the_warning_on_the_sheet_is_the_one_the_call_writes() {
    block_on(async {
        let mut input = full_access(EVERY_PART);
        input["access_warning"] = json!("Another wording.");
        let ask = asked("project_policy.save_full_access", input.clone()).await;
        assert_eq!(ask["words"], "Another wording.");
        input
            .as_object_mut()
            .expect("fields")
            .remove("access_warning");
        let ask = asked("project_policy.save_full_access", input).await;
        assert_eq!(ask["open"], true);
    });
}

#[test]
fn long_answers_that_differ_at_the_end_stay_two_answers() {
    block_on(async {
        let same = "a".repeat(LONG);
        let listed = format!(
            r#"{{"output":{{"items":[{{"id":7,"question":"Which?","options":["{same}1","{same}2"]}}],"next":null}}}}"#
        );
        let stub = Stub::start(move |request| match request["capability"].as_str() {
            Some("questions.list") => Reply::Text(listed.clone()),
            _ => naming(request),
        })
        .await;
        let session = stub.session();
        let input = json!({ "id": 7, "version": 1, "picks": [0, 1], "comment": null });
        let answer = session
            .call("agents-ui", Phase::Act, "questions.answer", &input)
            .await;
        let rows = &answer["ask"]["rows"];
        assert_eq!(rows[2], json!(["Chosen answer", format!("{same}1")]));
        assert_eq!(rows[3], json!(["Chosen answer", format!("{same}2")]));
        assert_eq!(answer["ask"]["open"], false);
        let many = json!({ "items": [{ "id": 7, "version": 1 }, { "id": 8, "version": 1 }] });
        let answer = session
            .call("agents-ui", Phase::Act, "questions.dismiss_many", &many)
            .await;
        assert_eq!(
            answer["ask"]["rows"],
            json!([["Question", "Which?"], ["Question", "Number 8"]])
        );
    });
}

#[test]
fn an_answer_the_host_does_not_hold_is_counted_from_one() {
    block_on(async {
        let input = json!({ "id": 9, "version": 1, "picks": [0, 2], "comment": "keep_this" });
        let ask = asked("questions.answer", input).await;
        assert_eq!(
            ask["rows"],
            json!([
                ["Question", "9"],
                ["Chosen option numbers", "1"],
                ["Chosen option numbers", "3"],
                ["Comment", "keep_this"]
            ])
        );
    });
}

#[test]
fn a_plugin_that_ships_with_the_app_is_never_called_outside() {
    block_on(async {
        for plugin in ["openai", "ollama", "voyage"] {
            let ask = asked("app_settings.remove_plugin", json!({ "id": plugin })).await;
            assert_eq!(ask["rows"], json!([["Built-in plugin", plugin]]));
        }
    });
}

#[test]
fn a_lookup_that_hangs_leaves_the_id_and_the_host_as_it_was() {
    block_on(async {
        let stub = Stub::start(|request| match request["capability"].as_str() {
            Some("projects.list") => Reply::Hang,
            _ => confirming(request),
        })
        .await;
        let timing = Timing {
            exchange: Duration::from_secs(8),
            retry: Duration::from_millis(5),
        };
        let session = Session::new(Ok(stub.endpoint.clone()), Box::new(|| false), timing);
        let begun = Instant::now();
        let input = json!({ "project": "p1" });
        let answer = ask_of(&session, "projects.remove", input).await;
        assert!(
            begun.elapsed() < Duration::from_secs(4),
            "{:?}",
            begun.elapsed()
        );
        assert_eq!(answer["ask"]["rows"], json!([["Project", "p1"]]));
        assert_ne!(session.state(), State::HostSilent);
        assert_eq!(stub.count("confirm"), 0);
        let ticket = answer["ask"]["ticket"].as_u64().expect("a ticket");
        let settled = session.settle(ticket, true, None).await;
        assert_ne!(
            settled["reply"]["refused"]["code"], "host_unanswered",
            "{settled}"
        );
    });
}

#[test]
fn the_sheets_words_are_the_ones_the_sandbox_and_settings_page_use() {
    let held = [
        include_str!("../../../kernel/sandbox/src/policy.rs"),
        include_str!("../../../kernel/sandbox/src/shared_folders.rs"),
        include_str!("../../../kernel/sandbox/src/toolchains.rs"),
    ]
    .concat();
    let sheet = include_str!("owner/parts.rs");
    for word in [
        "Sandboxed",
        "Own branch",
        "Full access",
        "Open",
        "Port 443 only",
        "Shared by agents with the same access",
        "One per agent",
        "Keep",
        "Clear when access is raised",
        "Clear every launch",
        "Allow all changes",
        "No delete or rename",
        "Read only",
        "When the agent is idle",
        "At its next start",
        "All local folders",
        "Chosen folders",
        "Read-only",
        "Read-write",
        "Node.js",
        "Python",
    ] {
        let quoted = format!("\"{word}\"");
        assert!(held.contains(&quoted) && sheet.contains(&quoted), "{word}");
    }
    for (kind, default) in [
        ("AgentNetwork", "Open"),
        ("ToolCacheScope", "Shared"),
        ("HomeCaches", "ClearWhenRaised"),
        ("IdeAgentFiles", "AllowAll"),
        ("AccessApply", "WhenIdle"),
        ("SharedScope", "All"),
        ("SharedAccess", "ReadOnly"),
    ] {
        let (_, body) = held.split_once(&format!("pub enum {kind} {{")).expect(kind);
        let (body, _) = body.split_once('}').expect(kind);
        assert!(
            body.contains(&format!("#[default]\n    {default},")),
            "{kind}"
        );
    }
}

#[test]
fn a_plugin_switch_says_what_happens_to_running_work() {
    block_on(async {
        let off = json!({ "id": "github", "on": false, "stop_runs": false });
        let ask = asked("app_settings.switch_plugin", off).await;
        assert_eq!(
            ask["rows"][2],
            json!([
                "Running work",
                "Not stopped. Its later calls to the plugin are refused"
            ])
        );
        let on = json!({ "id": "github", "on": true, "stop_runs": false });
        let ask = asked("app_settings.switch_plugin", on).await;
        assert_eq!(
            ask["rows"],
            json!([["Built-in plugin", "github"], ["Change", "Turn on"]])
        );
        assert_eq!(ask["open"], false);
    });
}

#[test]
fn only_the_owners_dialog_names_the_folder_of_a_lost_move_and_a_sheet_shows_it_first() {
    block_on(async {
        let planned = r#"{"project":"p1","folder":"/picked","made":[1,2],"others":[
            {"path":"/Users/a/code/shop","there":true},
            {"path":"/Users/a/CrazyAgent/shop","there":false}]}"#;
        let stub = Stub::start(move |request| match request["picking"].as_str() {
            Some("plan_project_folder") => Reply::Text(planned.to_owned()),
            Some("use_project_folder") => Reply::Say(r#"{"done":true}"#),
            _ => Reply::Usual,
        })
        .await;
        let session = picking(&stub);
        let capability = "owner.choose_project_folder";
        for named in [
            json!({ "project": "p1", "folder": "/etc" }),
            json!({ "folder": "/etc" }),
        ] {
            let reply = ask_of(&session, capability, named).await;
            assert_eq!(reply["reply"]["refused"]["code"], "sdk_input_invalid");
        }
        let answer = ask_of(&session, capability, json!({ "project": "p1" })).await;
        assert_eq!(answer["ask"]["kind"], "folder");
        assert_eq!(stub.count("pick"), 0, "nothing is sent before the owner");
        let ticket = answer["ask"]["ticket"].as_u64().unwrap();
        session.choose(ticket).await;
        let shown = session.settle(ticket, true, None).await;
        assert_eq!(shown["ask"]["kind"], "confirm");
        assert_eq!(shown["ask"]["detail"], "/picked");
        assert_eq!(
            shown["ask"]["rows"],
            json!([
                ["This project", "/picked"],
                [
                    "Not used",
                    "/Users/a/code/shop. The folder there stays as it is."
                ],
                [
                    "Not used",
                    "/Users/a/CrazyAgent/shop. No folder is there now."
                ],
            ])
        );
        let seen = stub.seen.lock().unwrap().clone();
        assert!(
            seen.iter()
                .all(|request| request["picking"] != "use_project_folder")
        );
        let pick = seen.iter().find(|request| request["op"] == "pick").unwrap();
        assert_eq!(pick["value"], r#"["p1","/picked"]"#);
        let second = shown["ask"]["ticket"].as_u64().unwrap();
        assert!(session.type_folder(second, "/etc")["path"].is_null());
        assert_eq!(session.choose(second).await, json!({ "cancelled": true }));
        let done = session.settle(second, true, None).await;
        assert_eq!(done["reply"]["ok"], json!({}));
        let seen = stub.seen.lock().unwrap().clone();
        let used = seen
            .iter()
            .find(|request| request["picking"] == "use_project_folder")
            .unwrap();
        let sent: Value = serde_json::from_str(used["value"].as_str().unwrap()).unwrap();
        assert_eq!(sent, serde_json::from_str::<Value>(planned).unwrap());
    });
}

#[test]
fn a_folder_the_host_refuses_for_a_lost_move_raises_no_sheet() {
    block_on(async {
        let stub = Stub::start(|request| match request["op"].as_str() {
            Some("pick") => Reply::Say(r#"{"refused":"projects_folder_renamed"}"#),
            _ => Reply::Usual,
        })
        .await;
        let session = picking(&stub);
        let input = json!({ "project": "p1" });
        let answer = ask_of(&session, "owner.choose_project_folder", input).await;
        let ticket = answer["ask"]["ticket"].as_u64().unwrap();
        session.choose(ticket).await;
        let refused = session.settle(ticket, true, None).await;
        assert!(refused["ask"].is_null());
        assert_eq!(
            refused["reply"]["refused"]["code"],
            "projects_folder_renamed"
        );
    });
}

/// A name an agent can give a file that would fake, reorder or hide a row, and what the sheet
/// may show for it.
const HOSTILE: [(&str, &str); 7] = [
    (
        "a\nGoes to the branch: safe",
        "a\\u000aGoes to the branch: safe",
    ),
    ("a\r\u{1b}[2K\tb", "a\\u000d\\u001b[2K\\u0009b"),
    ("a\u{202e}txt.exe", "a\\u202etxt.exe"),
    ("a\u{2066}b\u{2069}", "a\\u2066b\\u2069"),
    ("a\u{200b}\u{feff}b", "a\\u200b\\ufeffb"),
    ("a\u{85}b\u{2028}c\u{2029}d", "a\\u0085b\\u2028c\\u2029d"),
    ("a\u{e0041}b", "a\\u{e0041}b"),
];

fn hostile(request: &Value) -> Reply {
    if request["op"] != "call" || request["capability"] != "agent_desk.diff" {
        return naming(request);
    }
    let names: Vec<&str> = HOSTILE.iter().map(|(name, _)| *name).collect();
    let links: Vec<Value> = names
        .iter()
        .map(|name| json!({ "path": name, "leads_to": name }))
        .collect();
    let large = json!({
        "branch": names[0], "links": 7, "first_links": links, "programs": 7,
        "first_programs": names, "submodules": 7, "first_submodules": names,
    });
    let output = json!({ "total": 65, "cut": true, "tree": "a".repeat(40), "large": large });
    Reply::Say(Box::leak(
        json!({ "output": output }).to_string().into_boxed_str(),
    ))
}

#[test]
fn a_name_an_agent_made_up_can_neither_fake_nor_hide_a_row() {
    block_on(async {
        let stub = Stub::start(hostile).await;
        let message = "One line\nand another\u{202e}";
        let input = json!({ "id": "a1", "tree": "a".repeat(40), "message": message });
        let answer = stub
            .session()
            .call("agents-ui", Phase::Act, "agent_desk.accept_unshown", &input)
            .await;
        let ask = &answer["ask"];
        let rows = ask["rows"].as_array().expect("rows");
        let mut wanted = vec![json!(["Goes to the branch", HOSTILE[0].1])];
        for (_, shown) in HOSTILE {
            wanted.push(json!(["Link", format!("{shown} leads to {shown}")]));
            wanted.push(json!(["Program", shown]));
            wanted.push(json!(["Submodule", shown]));
        }
        wanted.push(json!(["Commit message", "One line\nand another\\u202e"]));
        for row in &wanted {
            assert!(rows.contains(row), "{row} in {rows:?}");
        }
        assert_eq!(rows.len(), wanted.len() + 6, "{rows:?}");
        let detail = ask["detail"].as_str().expect("detail");
        assert!(detail.contains("another\\u202e"), "{detail}");
    });
}
