//! The accounts page as the terminal's engine runs it, with the host's answers played by
//! the row.

use std::time::Instant;

use crazyagent_tui::js_host::{JsPlugin, Limits, Pump};
use serde_json::{Map, Value, json};
use ui::{Arrows, PageId, Target};

const MODELS: &str = include_str!("../../../plugins/t3/models-ui/dist/plugin.js");
const PUMPS_MAX: usize = 100_000;

/// What the host says to one capability while the owner refuses to add the account.
/// Inputs: the capability and the code the refusal carries. Output: the wire reply.
fn answer(capability: &str, code: &str) -> Value {
    let keyed = json!({ "method": "api_key", "label": "Use an API key", "url": "hidden",
        "url_preset": null, "key": "required", "model": "required" });
    let ok = match capability {
        "model.catalog" => json!({ "providers": [
            { "provider": "openai_api", "name": "OpenAI API", "methods": [keyed] }] }),
        "model.accounts" => json!({ "items": [], "more": false }),
        "model.add" => return json!({ "refused": { "kind": "failed", "code": code } }),
        _ => return json!({ "refused": { "kind": "failed", "code": "not_played" } }),
    };
    json!({ "ok": ok })
}

/// Answers the page's calls until its draw or press ends. Inputs: the page, the code for
/// the refused add and the calls made so far. Output: the drawn page as text, empty for
/// a press.
fn finish(plugin: &mut JsPlugin, code: &str, made: &mut Vec<String>) -> String {
    for _ in 0..PUMPS_MAX {
        match plugin.pump(Instant::now()) {
            Pump::Pending => std::thread::yield_now(),
            Pump::Calls(calls) => {
                for call in calls {
                    made.push(call.capability.clone());
                    plugin.answer(call.id, &answer(&call.capability, code));
                }
            }
            Pump::Acted => return String::new(),
            Pump::Drawn(reply) => {
                return serde_json::to_string(&reply.page.page().nodes).expect("the nodes");
            }
            other => panic!("expected a drawn page, got {other:?}"),
        }
    }
    panic!("the page did not settle in {PUMPS_MAX} pumps");
}

fn draw(plugin: &mut JsPlugin, code: &str, made: &mut Vec<String>) -> String {
    let arrows = Arrows {
        left: "<".into(),
        right: ">".into(),
        up: "^".into(),
        down: "v".into(),
    };
    let page = PageId::parse("accounts").expect("a page id");
    plugin
        .start_render_at(page, Target::None, Vec::new(), arrows, None, Instant::now())
        .expect("the render starts");
    finish(plugin, code, made)
}

/// The accounts page after the owner was asked to confirm a new account and the host
/// answered with one code. Input: the code. Output: the drawn page as text.
fn after_refused_add(code: &str) -> String {
    let mut plugin = JsPlugin::open("models-ui", MODELS, Limits::standard()).expect("it opens");
    let mut made = Vec::new();
    draw(&mut plugin, code, &mut made);
    let filled = [("account-name", "Work"), ("account-model", "gpt-5")];
    for (press, inputs) in [
        ("add-open", &[][..]),
        ("add-pick:openai_api", &[][..]),
        ("add-save", &filled[..]),
    ] {
        let inputs: Map<String, Value> = inputs
            .iter()
            .map(|&(id, value)| (id.to_owned(), Value::from(value)))
            .collect();
        plugin
            .start_act(press, &inputs, Instant::now())
            .expect("the press starts");
        finish(&mut plugin, code, &mut made);
        draw(&mut plugin, code, &mut made);
    }
    assert!(made.iter().any(|name| name == "model.add"), "{made:?}");
    draw(&mut plugin, code, &mut made)
}

#[test]
fn an_owner_who_closes_the_key_prompt_is_told_nothing_changed_and_no_code() {
    let shown = after_refused_add("owner_declined");
    assert!(
        shown.contains("Not confirmed, so nothing changed."),
        "{shown}"
    );
    assert!(!shown.contains("owner_declined"), "{shown}");
    assert!(!shown.contains("didn't work"), "{shown}");
}

#[test]
fn any_other_refusal_of_a_new_account_still_names_its_code() {
    let shown = after_refused_add("unheard_of");
    assert!(shown.contains("It didn't work (unheard_of)."), "{shown}");
}
