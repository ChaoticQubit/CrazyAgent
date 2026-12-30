use std::time::Instant;

use crazyagent_tui::js_host::{JsPlugin, Limits, Pump};
use serde_json::{Value, json};
use ui::{Arrows, Component, PageId, Target};

const CHANGES: &str = include_str!("../../../plugins/t3/changes-ui/dist/plugin.js");
/// One added line of 48 bytes, `a line an agent wrote, long enough for a page`, in base64.
const LINE: &str = "Ky5hIGxpbmUgYW4gYWdlbnQgd3JvdGUsIGxvbmcgZW5vdWdoIGZvciBhIHBhZ2UK";
const LINES: usize = 512;
const PUMPS_MAX: usize = 1_000;

/// What a host with one agent's change answers, each part of it as large as a part can be.
/// Input: the capability. Output: the wire reply.
fn answer(capability: &str) -> Value {
    let ok = match capability {
        "agent_desk.list" => json!({ "more": false, "items": [{ "id": "ag-1", "project": "p1",
            "harness": "claude-code", "task": "Rewrite it", "state": "stopped", "branch": "agent/x",
            "base": "b", "target": "main", "terminal": false, "started_ms": "1000",
            "session": false }] }),
        "agent_desk.changes" => json!({ "total": 1, "cut": false,
            "files": [{ "path": "src/a.rs", "status": "modified", "part": 0 }] }),
        "agent_desk.diff" => json!({ "total": 1, "cut": false, "tree": "a", "pages": 2,
            "continued": true, "lines": LINE.repeat(LINES), "large": null,
            "files": [{ "old_path": "src/a.rs", "new_path": "src/a.rs", "status": "modified",
                "old_mode": 33188, "new_mode": 33188, "similarity": null, "binary": false,
                "hunks": 1 }] }),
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
                    plugin.answer(call.id, &answer(&call.capability));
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
    let page = PageId::parse("changes").expect("a page id");
    plugin
        .start_render_at(page, target, Vec::new(), arrows, None, Instant::now())
        .expect("the render starts");
    finish(plugin)
}

#[test]
fn the_changes_page_draws_a_full_part_of_a_diff_and_its_accept() {
    let mut plugin =
        JsPlugin::open("changes-ui", CHANGES, Limits::standard()).expect("the page opens");
    let drawn = draw(&mut plugin);
    let lines: Vec<_> = drawn
        .iter()
        .filter_map(|component| match component {
            Component::Diff { lines, .. } => Some(lines),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(lines.len(), LINES);
    let wrote = "a line an agent wrote, long enough for a page";
    assert!(lines.iter().all(|line| line.text == wrote));
    let accepts = |component: &Component| matches!(component, Component::Button { action, .. } if action.id.as_str() == "accept:ag-1");
    assert!(drawn.iter().any(accepts));
}
