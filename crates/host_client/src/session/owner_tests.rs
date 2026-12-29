use super::words::{ACTIONS, VALUE_CHARS_MAX};
use super::{ASKS_MAX, Folder, KEY_BYTES_MAX, PUT_KEY, Phase, Session};
use crate::block_on;
use crate::session::tests::{Reply, Stub};
use kernel_plugin_host::generated::permissions::CONFIRMED;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use zeroize::Zeroizing;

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
        let declined = session.settle(ticket, false, None).await;
        assert_eq!(declined["reply"]["refused"]["code"], "owner_declined");
        let ticket = remove(&session).await["ask"]["ticket"].as_u64().unwrap();
        session.close("projects-ui", true).await;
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

/// Every capability the shell can raise a sheet for.
fn askable() -> BTreeSet<&'static str> {
    let folders = [
        Folder::SetHome,
        Folder::New,
        Folder::MoveHome,
        Folder::CopyIn,
        Folder::KeepPlace,
        Folder::Trash,
    ]
    .map(|folder| {
        let name = match folder {
            Folder::SetHome => "owner.set_projects_folder",
            Folder::New => "owner.new_project_folder",
            Folder::MoveHome => "projects.move_home",
            Folder::CopyIn => "owner.copy_folder_in",
            Folder::KeepPlace => "owner.add_folder_in_place",
            Folder::Trash => "owner.trash_project",
        };
        assert_eq!(Folder::of(name), Some(folder));
        name
    });
    let others = CONFIRMED.iter().copied().chain([PUT_KEY]);
    others.chain(folders).collect()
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
        (Some("call"), "agent_desk.list") => {
            Reply::Say(r#"{"output":{"items":[{"id":"a1","task":"Fix the cart"}],"more":false}}"#)
        }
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
        let ask = asked("agent_desk.discard", json!({ "id": "a9" })).await;
        assert_eq!(ask["rows"], json!([["Agent", "a9"]]));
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
        assert_eq!(
            ask["rows"],
            json!([
                ["Project", "Shop"],
                ["Access", "access: full"],
                ["Hidden paths", "/a"]
            ])
        );
    });
}

#[test]
fn text_a_page_supplies_is_one_bounded_line_of_data() {
    block_on(async {
        let message = format!("a\nConfirm\u{202e}b\u{7}{}", "x".repeat(VALUE_CHARS_MAX));
        let input = json!({ "project": "p1", "message": message });
        let ask = asked("agent_desk.commit_owner_files", input).await;
        let value = ask["rows"][1][1].as_str().unwrap();
        assert!(value.starts_with("a Confirmbx"), "{value}");
        assert!(value.ends_with(" (10 more characters)"), "{value}");
        assert_eq!(ask["rows"][1][0], "Commit message");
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
fn a_folder_sheet_keeps_the_whole_name_and_path() {
    block_on(async {
        let long = format!("/home/{}/shop", "d".repeat(VALUE_CHARS_MAX * 2));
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
        assert_eq!(new["ask"]["detail"], "a\u{202e}b");
        assert_eq!(new["ask"]["rows"], json!([["Folder name", "ab"]]));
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
