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
                 \"Proxy\", \"WeakRef\", \"Uint8Array\", \"ArrayBuffer\", \
                 \"SharedArrayBuffer\", \"Atomics\", \"FinalizationRegistry\", \
                 \"performance\", \"atob\", \"btoa\", \"DOMException\"]\
                 .filter((name) => name in globalThis).concat(\
                 Object.isFrozen(Host) ? Object.keys(Host) : [\"Host not frozen\"]).join(\",\")";
    let (_, pump) = rendered(&heading_plugin(probe), Limits::standard());
    assert_eq!(heading(pump), "call,subscribe");
}

#[test]
fn a_plugin_cannot_import_any_module() {
    let source = "import * as os from \"os\";\nexport function render() { return os; }\n";
    let opened = JsPlugin::open("probe", source, Limits::standard());
    assert_eq!(opened.err(), Some(Stop::Threw));
}

#[test]
fn the_host_call_with_no_engine_session_is_a_transport_failure() {
    let text = "JSON.stringify(await host.call(\"projects.cards\", {}))";
    let (_, pump) = rendered(&heading_plugin(text), Limits::standard());
    let want = r#"{"refused":{"kind":"failed","code":"sdk_transport_failed"}}"#;
    assert_eq!(heading(pump), want);
}

#[test]
fn a_plugin_over_its_memory_cap_is_stopped() {
    let text =
        "(() => { const kept = []; for (;;) kept.push(\"x\".repeat(1 << 20) + kept.length); })()";
    let limits = Limits {
        memory_bytes: 8 * 1024 * 1024,
        wall: Duration::from_secs(30),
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

/// A Home shell with a plugin opened and pumped until its page is drawn. Input: the
/// plugin's source. Output: the shell.
fn shell_with_plugin(source: &str) -> super::super::shell::Shell {
    use super::super::render_tests::{ready, shell_at};
    let mut shell = shell_at(ready(80, 24), super::super::screens::Place::Home);
    shell.open_plugin("Probe", source, Instant::now());
    for _ in 0..PUMPS_MAX {
        if shell.pump_plugin(Instant::now()) {
            break;
        }
        std::thread::yield_now();
    }
    assert!(!shell.plugin_running());
    shell
}

#[test]
fn plugin_text_with_a_direction_override_never_reaches_the_drawn_buffer() {
    let source = heading_plugin("\"\\u202Egnp.exe\"");
    let (_, pump) = rendered(&source, Limits::standard());
    assert!(
        matches!(pump, Pump::Stopped(Stop::Refused("ui_text_bidi"))),
        "{pump:?}"
    );
    let mut shell = shell_with_plugin(&source);
    let rows = super::super::render_tests::render(&mut shell, 80, 24);
    assert!(
        rows.iter().any(|row| row.contains("could not be drawn")),
        "{rows:#?}"
    );
    let drawn = rows.iter().flat_map(|row| row.chars());
    assert!(
        drawn
            .clone()
            .all(|char| !super::super::frame::bidi_control(char))
    );
}

#[test]
fn a_stopped_plugin_shows_its_load_error_and_esc_closes_it() {
    let mut shell = shell_with_plugin(&heading_plugin("(() => { throw new Error(\"no\"); })()"));
    let rows = super::super::render_tests::render(&mut shell, 80, 24);
    assert!(
        rows.iter().any(|row| row.contains("This plugin failed")),
        "{rows:#?}"
    );
    shell.key(super::super::keys::Key::Esc);
    let rows = super::super::render_tests::render(&mut shell, 80, 24);
    assert!(rows.iter().all(|row| !row.contains("This plugin failed")));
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
fn a_plugin_page_draws_inside_the_shell() {
    let mut shell = shell_with_plugin(&heading_plugin("\"Seven keys\""));
    let rows = super::super::render_tests::render(&mut shell, 80, 24);
    assert!(rows.iter().any(|row| row.contains("Probe")), "{rows:#?}");
    assert!(
        rows.iter().any(|row| row.contains("Seven keys")),
        "{rows:#?}"
    );
}

#[test]
fn a_plugin_page_whose_root_is_not_a_dialog_shows_the_load_error() {
    let source = "export function render() {\n\
                  return { page: { root: 0, nodes: [\n\
                  { component: { kind: \"heading\", text: \"Loose\" } }] }, kinds: [] };\n\
                  }\n";
    let mut shell = shell_with_plugin(source);
    let rows = super::super::render_tests::render(&mut shell, 80, 24);
    assert!(
        rows.iter().any(|row| row.contains("could not be drawn")),
        "{rows:#?}"
    );
    assert!(rows.iter().all(|row| !row.contains("Loose")));
}

#[test]
fn a_plugin_title_that_cannot_be_drawn_opens_under_the_host_title() {
    use super::super::render_tests::{ready, render, shell_at};
    let long = "t".repeat(::ui::TEXT_BYTES_MAX + 1);
    for title in [
        "\u{202e}gnp.exe",
        "a\u{1b}]52;c;aGk=\u{7}",
        "",
        long.as_str(),
    ] {
        let mut shell = shell_at(ready(80, 24), super::super::screens::Place::Home);
        let pending = heading_plugin("await new Promise(() => {})");
        shell.open_plugin(title, &pending, Instant::now());
        assert!(shell.plugin_running(), "the render is still pending");
        let rows = render(&mut shell, 80, 24);
        assert!(
            rows.iter()
                .any(|row| row.contains(super::PLUGIN_TITLE_FALLBACK)),
            "{rows:#?}"
        );
        assert!(
            title.is_empty() || rows.iter().all(|row| !row.contains(title)),
            "{rows:#?}"
        );
    }
    assert_eq!(super::plugin_title("Keys"), "Keys");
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
