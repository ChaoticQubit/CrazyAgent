use std::time::Instant;

use crazyagent_tui::js_host::{JsPlugin, Limits, Pump};
use serde_json::{Value, json};
use ui::{Arrows, Component, PageId, Target};

const AGENTS: &str = include_str!("../../../plugins/t3/agents-ui/dist/plugin.js");
/// One line a harness printed, `{"type":"result","result":"Héllo from the agent"}`, in base64.
const PRINTED: &str = "eyJ0eXBlIjoicmVzdWx0IiwicmVzdWx0IjoiSMOpbGxvIGZyb20gdGhlIGFnZW50In0K";
const PUMPS_MAX: usize = 1_000;

fn agent(id: &str, task: &str, state: &str) -> Value {
    json!({ "id": id, "project": "p1", "harness": "claude-code", "task": task, "state": state,
        "branch": "agent/x", "base": "b", "target": "main", "terminal": false, "started_ms": "1000",
        "session": false })
}

/// What a host with one running and one stopped agent answers. Inputs: the capability and its
/// input. Output: the wire reply.
fn answer(capability: &str, input: &Value) -> Value {
    let ok = match capability {
        "agent_desk.repository" => {
            json!({ "state": "ready", "files": 0, "commit": [], "left_out": [], "digest": "" })
        }
        "agent_desk.list" => json!({ "more": false, "items": [
            agent("ag-1", "Fix the login page\nand say why", "running"),
            agent("ag-2", "Old work", "stopped")] }),
        "agent_desk.finished" | "agent_desk.leftovers" => json!({ "items": [], "more": false }),
        "agent_desk.counts" => json!({ "items": [], "places": [], "more": false }),
        "agent_desk.output" if input["from"] == "0" => {
            json!({ "data": PRINTED, "next": "9", "ended": false, "dropped": "0" })
        }
        "agent_desk.output" => json!({ "data": "", "next": "9", "ended": false, "dropped": "0" }),
        "agent_desk.given" => json!({ "chunks": ["Use tabs."], "more": false, "unsent": false }),
        "harness.list" => json!([{ "id": "claude-code", "name": "c", "path": "/bin/c",
            "version": null, "chosen": false }]),
        "model.pick" => json!({ "account": "1", "model": "" }),
        _ => return json!({ "refused": { "kind": "failed", "code": "sdk_transport_failed" } }),
    };
    json!({ "ok": ok })
}

/// Answers the page's calls until its draw or press ends. Input: the page. Output: the
/// components drawn, or none for a press.
fn finish(plugin: &mut JsPlugin) -> Vec<Component> {
    for _ in 0..PUMPS_MAX {
        match plugin.pump(Instant::now()) {
            Pump::Pending => std::thread::yield_now(),
            Pump::Calls(calls) => {
                for call in calls {
                    plugin.answer(call.id, &answer(&call.capability, &call.input));
                }
            }
            Pump::Acted => return Vec::new(),
            Pump::Drawn(reply) => {
                let nodes = &reply.page.page().nodes;
                return nodes.iter().map(|node| node.component.clone()).collect();
            }
            other => panic!("expected a drawn page, got {other:?}"),
        }
    }
    panic!("the page did not settle in {PUMPS_MAX} pumps");
}

fn draw(plugin: &mut JsPlugin) -> Vec<Component> {
    let arrows = Arrows {
        left: "←".into(),
        right: "→".into(),
        up: "↑".into(),
        down: "↓".into(),
    };
    let target: Target =
        serde_json::from_str(r#"{"kind":"project","id":"p1"}"#).expect("a project target");
    let page = PageId::parse("agents").expect("a page id");
    plugin
        .start_render_at(page, target, Vec::new(), arrows, None, Instant::now())
        .expect("the render starts");
    finish(plugin)
}

fn press(plugin: &mut JsPlugin, id: &str) {
    plugin
        .start_act(id, &serde_json::Map::new(), Instant::now())
        .expect("the press starts");
    finish(plugin);
}

#[test]
fn the_terminal_engine_draws_the_agents_a_transcript_and_the_instructions() {
    let mut plugin = JsPlugin::open("agents-ui", AGENTS, Limits::standard()).expect("it opens");
    let says = |drawn: &[Component], words: &str| {
        serde_json::to_string(drawn)
            .expect("the components")
            .contains(words)
    };
    let first = draw(&mut plugin);
    for words in ["Fix the login page", "Old work", "Start agent"] {
        assert!(says(&first, words), "{words}");
    }
    assert!(!says(&first, "and say why") && !says(&first, "desktop_only"));
    press(&mut plugin, "pick:ag-1");
    let picked = draw(&mut plugin);
    for words in ["H\u{e9}llo from the agent", "Message to the agent"] {
        assert!(says(&picked, words), "{words}");
    }
    press(&mut plugin, "given:ag-1");
    let sheet = draw(&mut plugin);
    assert!(says(&sheet, "Use tabs.") && says(&sheet, "and say why"));
    assert!(
        sheet
            .iter()
            .any(|component| matches!(component, Component::Drawer { .. }))
    );
}
