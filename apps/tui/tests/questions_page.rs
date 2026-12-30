use std::time::Instant;

use crazyagent_tui::js_host::{JsPlugin, Limits, Pump};
use ui::{Arrows, Component, PageId, Target};

const QUESTIONS: &str = include_str!("../../../plugins/t3/questions-ui/dist/plugin.js");
const PUMPS_MAX: usize = 1_000;

/// The bundled page with its `render` given a host that serves one pending question. Output:
/// the module source.
fn served() -> String {
    let renamed = QUESTIONS.replace("async function render(", "async function draw(");
    assert_ne!(renamed, QUESTIONS, "the bundle declares render");
    format!(
        "{renamed}\n\
         const item = {{ id: \"5\", project: \"p1\", asker: \"agent:7\", asker_task: \"Fix the cart\", question: \"Which store?\",\n\
         kind: \"single\", options: [\"SQLite\", \"Postgres\"], recommended: \"SQLite\", context: null,\n\
         status: \"pending\", version: \"3\", answer: null, created: \"1000\", settled: null, closed_by: null }};\n\
         const host = {{ call: async () => ({{ ok: {{ items: [item], next: null }} }}) }};\n\
         async function render(_host, input) {{ return draw(host, input); }}\n"
    )
}

/// The components the terminal's engine draws for one project's questions page. Input: the
/// module source. Output: the components of the checked reply.
fn components(source: &str) -> Vec<Component> {
    let mut plugin =
        JsPlugin::open("questions-ui", source, Limits::standard()).expect("the page opens");
    let arrows = Arrows {
        left: "←".into(),
        right: "→".into(),
        up: "↑".into(),
        down: "↓".into(),
    };
    let target: Target =
        serde_json::from_str(r#"{"kind":"project","id":"p1"}"#).expect("a project target");
    let page = PageId::parse("questions").expect("a page id");
    plugin
        .start_render_at(page, target, Vec::new(), arrows, None, Instant::now())
        .expect("the render starts");
    for _ in 0..PUMPS_MAX {
        match plugin.pump(Instant::now()) {
            Pump::Pending => std::thread::yield_now(),
            Pump::Calls(calls) => {
                for call in calls {
                    plugin.answer(
                        call.id,
                        &serde_json::json!({ "refused": { "kind": "failed", "code": "sdk_transport_failed" } }),
                    );
                }
            }
            Pump::Drawn(reply) => {
                return reply
                    .page
                    .page()
                    .nodes
                    .iter()
                    .map(|node| node.component.clone())
                    .collect();
            }
            other => panic!("expected a drawn page, got {other:?}"),
        }
    }
    panic!("the render did not settle in {PUMPS_MAX} pumps");
}

fn says(components: &[Component], words: &str) -> bool {
    components.iter().any(|component| {
        matches!(component, Component::Text { text, .. } | Component::LoadError { text } if text.contains(words))
    })
}

#[test]
fn the_shared_questions_page_draws_a_waiting_question_in_the_terminal_engine() {
    let drawn = components(&served());
    assert!(says(&drawn, "Which store?"));
    assert!(drawn.iter().any(
        |component| matches!(component, Component::Heading { text } if text == "Fix the cart")
    ));
    let offered = drawn.iter().find_map(|component| match component {
        Component::RadioGroup {
            choices, selected, ..
        } => {
            let labels: Vec<&str> = choices.iter().map(|each| each.label.as_str()).collect();
            Some((labels, *selected))
        }
        _ => None,
    });
    let expected = (vec!["SQLite (recommended)", "Postgres"], None);
    assert_eq!(offered, Some(expected));
}

#[test]
fn the_shared_questions_page_says_so_when_its_call_is_refused() {
    let drawn = components(QUESTIONS);
    assert!(says(&drawn, "Couldn't load questions."));
}
