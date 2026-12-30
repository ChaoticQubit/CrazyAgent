//! The skills page as the terminal's engine runs it, with the host's answers played by the
//! row.

use std::time::Instant;

use crazyagent_tui::js_host::{JsPlugin, Limits, Pump};
use serde_json::{Map, Value, json};
use ui::{Arrows, PageId, Target};

const PACKS: &str = include_str!("../../../plugins/t3/packs-ui/dist/plugin.js");
const PUMPS_MAX: usize = 100_000;

/// What the host says to one call of the page.
fn answer(capability: &str) -> Value {
    let ok = match capability {
        "packs.skills" | "packs.hooks" => json!([]),
        "projects.list" => json!({ "items": [], "more": false }),
        "packs.find_skills" => json!({ "more": 0, "left": [], "left_more": 0, "skills": [
            { "tools": ["claude", "codex"], "folder": "a", "name": "review", "description": "Reviews." },
            { "tools": ["codex"], "folder": "b", "name": "deploy", "description": "Deploys." },
        ] }),
        "packs.import_skills" => json!([
            { "name": "deploy", "problem": null, "left_out": [], "left_out_count": 0 },
        ]),
        other => panic!("the page asked for {other}"),
    };
    json!({ "ok": ok })
}

/// Answers the page's calls until its draw or press ends, keeping each call. Output: the
/// drawn page as text, empty for a press.
fn finish(plugin: &mut JsPlugin, made: &mut Vec<(String, Value)>) -> String {
    for _ in 0..PUMPS_MAX {
        match plugin.pump(Instant::now()) {
            Pump::Pending => std::thread::yield_now(),
            Pump::Calls(calls) => {
                for call in calls {
                    let input = serde_json::to_value(&call.input).expect("the input");
                    made.push((call.capability.clone(), input));
                    plugin.answer(call.id, &answer(&call.capability));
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

fn draw(plugin: &mut JsPlugin, made: &mut Vec<(String, Value)>) -> String {
    let arrows = Arrows {
        left: "<".into(),
        right: ">".into(),
        up: "^".into(),
        down: "v".into(),
    };
    let page = PageId::parse("skills").expect("a page id");
    plugin
        .start_render_at(page, Target::None, Vec::new(), arrows, None, Instant::now())
        .expect("the render starts");
    finish(plugin, made)
}

#[test]
fn the_owners_skills_are_listed_and_imported_in_the_terminal_app() {
    let mut plugin = JsPlugin::open("packs-ui", PACKS, Limits::standard()).expect("it opens");
    let mut made = Vec::new();
    let first = draw(&mut plugin, &mut made);
    assert!(first.contains("Import my skills"), "{first}");
    assert!(made.iter().all(|(name, _)| name != "packs.find_skills"));
    let mut press = |id: &str, inputs: &[(&str, &str)]| {
        let inputs: Map<String, Value> = inputs
            .iter()
            .map(|&(id, value)| (id.to_owned(), Value::from(value)))
            .collect();
        plugin
            .start_act(id, &inputs, Instant::now())
            .expect("the press starts");
        finish(&mut plugin, &mut made);
        draw(&mut plugin, &mut made)
    };
    let listed = press("import", &[]);
    assert!(
        listed.contains("review (Claude Code and Codex)"),
        "{listed}"
    );
    let after = press("import-go", &[("pick-0", "false"), ("pick-1", "true")]);
    assert!(after.contains("Imported deploy."), "{after}");
    let sent = made.iter().find(|(name, _)| name == "packs.import_skills");
    assert_eq!(
        sent.expect("asked").1,
        json!({ "project": null, "skills": [
            { "tool": "codex", "folder": "b", "name": "deploy", "description": "Deploys." },
        ] })
    );
}
