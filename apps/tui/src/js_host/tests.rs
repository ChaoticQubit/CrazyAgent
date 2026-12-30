use std::time::{Duration, Instant};

use ::ui::{Component, Page};

use super::{JsPlugin, Limits, Pump, Stop, loading_page, stopped_page};

/// The most pumps a row waits for a call to settle.
const PUMPS_MAX: usize = 1_000;

/// The TUI's Unicode arrow glyphs, as a render input carries them. Output: the arrows.
fn arrows() -> ::ui::Arrows {
    ::ui::Arrows {
        left: "←".into(),
        right: "→".into(),
        up: "↑".into(),
        down: "↓".into(),
    }
}

/// Caps for rows about the time cap: the standard memory and a short wall clock. Rows about
/// anything else use the standard caps, so a loaded test machine cannot stop them.
fn quick() -> Limits {
    Limits {
        memory_bytes: super::PLUGIN_MEMORY_BYTES_MAX,
        wall: Duration::from_millis(200),
    }
}

/// A plugin module whose render returns a dialog holding one heading with the given text
/// expression. Input: a JS expression for the text, evaluated in an async render with
/// `host`. Output: the module source.
fn heading_plugin(text: &str) -> String {
    format!(
        "export async function render(host, input) {{\n\
         const text = {text};\n\
         return {{ page: {{ root: 0, nodes: [\n\
         {{ component: {{ kind: \"dialog\", title: \"Probe\" }}, children: [1] }},\n\
         {{ component: {{ kind: \"heading\", text }} }}] }}, kinds: [] }};\n\
         }}\n"
    )
}

/// Pumps until the running call settles. Input: the plugin. Output: the settled pump.
fn settle(plugin: &mut JsPlugin) -> Pump {
    for _ in 0..PUMPS_MAX {
        match plugin.pump(Instant::now()) {
            Pump::Pending => std::thread::yield_now(),
            settled => return settled,
        }
    }
    panic!("the call did not settle in {PUMPS_MAX} pumps");
}

/// The heading text of a drawn reply. Input: the pump. Output: the text.
fn heading(pump: Pump) -> String {
    let Pump::Drawn(reply) = pump else {
        panic!("expected a drawn page, got {pump:?}");
    };
    let page: &Page = reply.page.page();
    let Component::Heading { text } = &page.nodes[1].component else {
        panic!("node 1 is a heading");
    };
    text.clone()
}

/// Opens a plugin from source and runs one render. Inputs: the source and the caps.
/// Output: the plugin and the settled pump.
fn rendered(source: &str, limits: Limits) -> (JsPlugin, Pump) {
    let mut plugin = JsPlugin::open("probe", source, limits).expect("the plugin opens");
    plugin
        .start_render(Vec::new(), arrows(), Instant::now())
        .expect("the render starts");
    let pump = settle(&mut plugin);
    (plugin, pump)
}

#[test]
fn a_plugin_has_only_the_host_global() {
    let probe = "[\"console\", \"print\", \"std\", \"os\", \"scriptArgs\", \"setTimeout\", \
                 \"setInterval\", \"fetch\", \"require\", \"process\", \"Worker\", \"bjson\", \
                 \"Proxy\", \"WeakRef\", \"DataView\", \"ArrayBuffer\", \
                 \"SharedArrayBuffer\", \"Atomics\", \"FinalizationRegistry\", \
                 \"performance\", \"atob\", \"btoa\", \"DOMException\"]\
                 .filter((name) => name in globalThis).concat(\
                 Object.isFrozen(Host) ? Object.keys(Host) : [\"Host not frozen\"]).join(\",\")";
    let (_, pump) = rendered(&heading_plugin(probe), Limits::standard());
    assert_eq!(heading(pump), "call,subscribe");
}

#[test]
fn a_plugin_holds_bytes_without_the_engines_own_buffers() {
    let probe = "(() => { const made = new Uint8Array(2); made[0] = 104; \
                 const from = Uint8Array.from([1, 2, 259]); \
                 return [made.length, ...made, from.length, ...from, \
                 from.slice(1).length, new Uint8Array(from).length, \
                 Object.keys(globalThis).length].join(); })()";
    let (_, pump) = rendered(&heading_plugin(probe), Limits::standard());
    assert_eq!(heading(pump), "2,104,0,3,1,2,3,2,3,0");
    let huge = heading_plugin("`${new Uint8Array(2 ** 31).length}`");
    let (_, pump) = rendered(&huge, Limits::standard());
    assert!(matches!(pump, Pump::Stopped(_)), "{pump:?}");
}

#[test]
fn every_bundled_plugin_opens_and_names_nothing_this_host_lacks() {
    let lacking = [
        "TextEncoder",
        "TextDecoder",
        "structuredClone",
        "setTimeout",
        "queueMicrotask",
        "ArrayBuffer",
    ];
    for (name, source) in crate::app::places::BUNDLES {
        let opened = JsPlugin::open(name, source, Limits::standard());
        assert!(opened.is_ok(), "{name}: {:?}", opened.err());
        for word in lacking {
            assert!(!source.contains(word), "{name} names {word}");
        }
    }
}

#[test]
fn a_plugin_cannot_import_any_module() {
    let source = "import * as os from \"os\";\nexport function render() { return os; }\n";
    let opened = JsPlugin::open("probe", source, Limits::standard());
    assert_eq!(opened.err(), Some(Stop::Threw));
}

#[test]
fn a_host_call_waits_for_the_answer_the_frame_hands_back() {
    let text = "JSON.stringify(await host.call(\"projects.cards\", { limit: 2 }))";
    let (mut plugin, pump) = rendered(&heading_plugin(text), Limits::standard());
    let Pump::Calls(calls) = pump else {
        panic!("expected a call, got {pump:?}");
    };
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].capability, "projects.cards");
    assert_eq!(calls[0].input, serde_json::json!({ "limit": 2 }));
    plugin.answer(calls[0].id, &serde_json::json!({ "ok": 7 }));
    assert_eq!(heading(settle(&mut plugin)), r#"{"ok":7}"#);
}

fn asking(started: Instant) -> (JsPlugin, u64) {
    let text = "JSON.stringify(await host.call(\"projects.cards\", {}))";
    let mut plugin = JsPlugin::open("probe", &heading_plugin(text), quick()).expect("opens");
    plugin
        .start_render(Vec::new(), arrows(), started)
        .expect("the render starts");
    let Pump::Calls(calls) = plugin.pump(started) else {
        panic!("the render asks the host");
    };
    (plugin, calls[0].id)
}

#[test]
fn time_waiting_for_the_host_is_not_the_plugins_running_time() {
    let started = Instant::now();
    let (mut plugin, call) = asking(started);
    let slow = started + quick().wall * 10;
    assert!(matches!(plugin.pump(slow), Pump::Pending));
    plugin.answer(call, &serde_json::json!({ "ok": 7 }));
    assert!(matches!(plugin.pump(slow), Pump::Drawn(_)));
}

#[test]
fn a_host_that_never_answers_stops_the_call_at_the_host_wait_bound() {
    let started = Instant::now();
    let (mut plugin, _) = asking(started);
    let near = started + Duration::from_millis(super::HOST_WAIT_MS_MAX) - Duration::from_secs(60);
    assert!(matches!(plugin.pump(near), Pump::Pending));
    let over = near + Duration::from_secs(120);
    assert!(matches!(plugin.pump(over), Pump::Stopped(Stop::Time)));
}

#[test]
fn a_plugin_that_spins_between_host_calls_is_stopped_at_its_cap_in_total() {
    let text = "await (async () => { for (;;) { await host.call(\"a.b\", {}); \
                const until = Date.now() + 120; while (Date.now() < until) {} } })()";
    let mut plugin = JsPlugin::open("probe", &heading_plugin(text), quick()).expect("opens");
    plugin
        .start_render(Vec::new(), arrows(), Instant::now())
        .expect("the render starts");
    let mut answered = 0;
    let stopped = loop {
        match plugin.pump(Instant::now()) {
            Pump::Calls(calls) => {
                answered += calls.len();
                for call in calls {
                    plugin.answer(call.id, &serde_json::json!({ "ok": 1 }));
                }
            }
            Pump::Pending if answered < 10 => {}
            other => break other,
        }
    };
    assert!(matches!(stopped, Pump::Stopped(Stop::Time)), "{stopped:?}");
    assert!(answered <= 3, "stopped after {answered} answers");
}

#[test]
fn a_host_kept_from_an_earlier_entry_makes_no_call() {
    let source = "let kept;\n\
        export async function render(host) {\n\
        const said = kept ? JSON.stringify(await kept.call(\"projects.create\", {})) : \"first\";\n\
        kept = host;\n\
        return { page: { root: 0, nodes: [{ component: { kind: \"dialog\", title: \"Probe\" }, \
        children: [1] }, { component: { kind: \"heading\", text: said } }] }, kinds: [] };\n\
        }\n";
    let (mut plugin, pump) = rendered(source, Limits::standard());
    assert_eq!(heading(pump), "first");
    plugin
        .start_render(Vec::new(), arrows(), Instant::now())
        .expect("the render starts again");
    let want = r#"{"refused":{"kind":"failed","code":"sdk_call_ended"}}"#;
    assert_eq!(heading(settle(&mut plugin)), want);
}

#[test]
fn a_plugin_past_its_call_budget_is_stopped() {
    let text =
        "(await Promise.all(Array.from({ length: 257 }, () => host.call(\"a.b\", {})))).join()";
    let (_, pump) = rendered(&heading_plugin(text), Limits::standard());
    assert!(
        matches!(pump, Pump::Stopped(Stop::Refused("ui_plugin_host_calls"))),
        "{pump:?}"
    );
}

#[test]
fn a_plugin_over_its_memory_cap_is_stopped() {
    let text =
        "(() => { const kept = []; for (;;) kept.push(\"x\".repeat(1 << 20) + kept.length); })()";
    let limits = Limits {
        memory_bytes: 8 * 1024 * 1024,
        wall: Duration::from_millis(super::PLUGIN_WALL_MS_MAX),
    };
    let (_, pump) = rendered(&heading_plugin(text), limits);
    assert!(matches!(pump, Pump::Stopped(Stop::Memory)), "{pump:?}");
}

#[test]
fn a_plugin_over_its_time_cap_is_stopped() {
    let text = "(() => { for (;;) {} })()";
    let started = Instant::now();
    let (_, pump) = rendered(&heading_plugin(text), quick());
    assert!(matches!(pump, Pump::Stopped(Stop::Time)), "{pump:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_never_settling_render_is_stopped_at_the_wall_clock_cap() {
    let text = "await new Promise(() => {})";
    let mut plugin = JsPlugin::open("probe", &heading_plugin(text), quick()).expect("opens");
    let started = Instant::now();
    plugin
        .start_render(Vec::new(), arrows(), started)
        .expect("the render starts");
    assert!(matches!(plugin.pump(started), Pump::Pending));
    let late = started + quick().wall + Duration::from_millis(1);
    assert!(matches!(plugin.pump(late), Pump::Stopped(Stop::Time)));
    assert!(!plugin.running());
}

#[test]
fn a_reply_with_a_terminal_control_is_refused_and_stops_the_plugin() {
    let (mut plugin, pump) = rendered(
        &heading_plugin("\"\\u001b]52;c;aGk=\\u0007\""),
        Limits::standard(),
    );
    assert!(
        matches!(pump, Pump::Stopped(Stop::Refused("ui_text_control"))),
        "{pump:?}"
    );
    let again = plugin.start_render(Vec::new(), arrows(), Instant::now());
    assert_eq!(again, Err(Stop::Refused("ui_text_control")));
}

#[test]
fn the_client_keys_reach_the_render_input() {
    let text =
        "input.client + \" \" + input.keys.map((key) => key.keys + \"=\" + key.meaning).join()";
    let mut plugin =
        JsPlugin::open("probe", &heading_plugin(text), Limits::standard()).expect("opens");
    let keys = vec![::ui::KeyHint {
        keys: "Enter".into(),
        meaning: "Open".into(),
    }];
    plugin
        .start_render(keys, arrows(), Instant::now())
        .expect("the render starts");
    assert_eq!(heading(settle(&mut plugin)), "tui Enter=Open");
}

#[test]
fn an_act_over_the_time_cap_is_stopped() {
    let source = format!(
        "{}export function act() {{ for (;;) {{}} }}\n",
        heading_plugin("\"ok\"")
    );
    let mut plugin = JsPlugin::open("probe", &source, quick()).expect("opens");
    plugin
        .start_act("go", &serde_json::Map::new(), Instant::now())
        .expect("the act starts");
    assert!(matches!(settle(&mut plugin), Pump::Stopped(Stop::Time)));
}

#[test]
fn the_host_pages_pass_the_ui_check() {
    for stop in [
        Stop::Time,
        Stop::Memory,
        Stop::Threw,
        Stop::Refused("ui_bad_id"),
    ] {
        let page = stopped_page("Keys", stop);
        assert!(matches!(
            page.page().nodes[1].component,
            Component::LoadError { .. }
        ));
    }
    let loading = loading_page("Keys");
    assert!(matches!(
        loading.page().nodes[1].component,
        Component::Loading { .. }
    ));
}

#[test]
#[should_panic(expected = "one call at a time")]
fn a_second_call_while_one_runs_panics() {
    let mut plugin =
        JsPlugin::open("probe", &heading_plugin("\"a\""), Limits::standard()).expect("opens");
    plugin
        .start_render(Vec::new(), arrows(), Instant::now())
        .expect("the render starts");
    let _ = plugin.start_render(Vec::new(), arrows(), Instant::now());
}

#[test]
fn a_plugin_that_replaces_the_promise_then_is_still_stopped_at_its_time_cap() {
    let source = format!(
        "Promise.prototype.then = function () {{ for (;;) {{}} }};\n{}",
        heading_plugin("\"ok\"")
    );
    let started = Instant::now();
    let (_, pump) = rendered(&source, quick());
    assert!(matches!(pump, Pump::Stopped(Stop::Time)), "{pump:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_plugin_that_hangs_the_promise_constructor_is_stopped_when_a_call_starts() {
    let source = format!(
        "Object.defineProperty(Promise.prototype, \"constructor\", \
         {{ get() {{ for (;;) {{}} }} }});\n{}",
        heading_plugin("\"ok\"")
    );
    let mut plugin = JsPlugin::open("probe", &source, quick()).expect("opens");
    let started = Instant::now();
    assert_eq!(
        plugin.start_render(Vec::new(), arrows(), started),
        Err(Stop::Time)
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!plugin.running());
}

#[test]
fn a_render_input_the_ui_check_refuses_stops_the_plugin_before_it_runs() {
    let mut plugin =
        JsPlugin::open("probe", &heading_plugin("\"ok\""), Limits::standard()).expect("opens");
    let mut bad = arrows();
    bad.left = "\u{202e}".into();
    let refused = plugin.start_render(Vec::new(), bad, Instant::now());
    assert_eq!(refused, Err(Stop::Refused("ui_text_bidi")));
    assert!(!plugin.running());
    assert_eq!(
        plugin.start_render(Vec::new(), arrows(), Instant::now()),
        refused
    );
}

#[test]
#[should_panic(expected = "memory cap above")]
fn a_memory_cap_over_the_maximum_is_refused_at_open() {
    let limits = Limits {
        memory_bytes: super::PLUGIN_MEMORY_BYTES_MAX + 1,
        wall: Duration::from_millis(super::PLUGIN_WALL_MS_MAX),
    };
    let _ = JsPlugin::open("probe", &heading_plugin("\"a\""), limits);
}

#[test]
#[should_panic(expected = "wall clock cap above")]
fn a_wall_cap_over_the_maximum_is_refused_at_open() {
    let limits = Limits {
        memory_bytes: super::PLUGIN_MEMORY_BYTES_MAX,
        wall: Duration::from_millis(super::PLUGIN_WALL_MS_MAX + 1),
    };
    let _ = JsPlugin::open("probe", &heading_plugin("\"a\""), limits);
}

#[test]
fn a_plugin_is_handed_the_page_and_target_it_is_started_at_and_main_by_default() {
    let source = heading_plugin("input.page + ' ' + JSON.stringify(input.target)");
    let mut plugin = JsPlugin::open("probe", &source, Limits::standard()).expect("opens");
    let target = ::ui::Target::Run {
        id: ::ui::TargetId::parse("run:7").expect("a run id"),
    };
    let page = ::ui::PageId::parse("run").expect("a page id");
    plugin
        .start_render_at(page, target, Vec::new(), arrows(), None, Instant::now())
        .expect("the render starts");
    assert_eq!(
        heading(settle(&mut plugin)),
        "run {\"kind\":\"run\",\"id\":\"run:7\"}"
    );
    let (_, pump) = rendered(&source, Limits::standard());
    assert_eq!(heading(pump), "main {\"kind\":\"none\"}");
}
