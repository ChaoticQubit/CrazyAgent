use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder};
use tauri::webview::InvokeRequest;
use tauri::{App, PhysicalPosition, PhysicalSize, Url, Webview, WebviewUrl, WebviewWindowBuilder};

use super::*;
use crate::terminal_menu::MenuTarget;

const PAGE_ORIGIN: &str = "tauri://localhost";
const EDITOR_ORIGIN: &str = "http://127.0.0.1:41000";

struct As(Webview<MockRuntime>);

impl AsRef<Webview<MockRuntime>> for As {
    fn as_ref(&self) -> &Webview<MockRuntime> {
        &self.0
    }
}

fn url(text: &str) -> Url {
    text.parse().unwrap()
}

/// The shell's app with its page window and one editor view in it.
fn app_with_an_editor() -> (App<MockRuntime>, As, As) {
    let (app, page, editor) = app_and_view();
    (app, page, As(editor.view))
}

fn app_and_view() -> (App<MockRuntime>, As, EditorView<MockRuntime>) {
    let app = mock_builder()
        .invoke_handler(tauri::generate_handler![
            crate::terminal_menu::terminal_menu,
            crate::window_theme::window_theme
        ])
        .manage(MenuTarget::default())
        .build(tauri::generate_context!(test = true))
        .unwrap();
    let page = WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
        .build()
        .unwrap();
    let editor = open(
        app.handle(),
        url(&format!("{EDITOR_ORIGIN}/")),
        41001,
        false,
    )
    .unwrap();
    let page = As(page.as_ref().clone());
    (app, page, editor)
}

fn call(from: &As, origin: &str, command: &str, body: Value) -> Result<(), String> {
    let request = InvokeRequest {
        cmd: command.into(),
        callback: CallbackFn(0),
        error: CallbackFn(1),
        url: url(origin),
        body: InvokeBody::Json(body),
        headers: Default::default(),
        invoke_key: INVOKE_KEY.to_string(),
    };
    get_ipc_response(from, request)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Every command `build.rs` declares.
fn commands() -> Vec<&'static str> {
    let build = include_str!("../../build.rs");
    let (_, list) = build.split_once("const COMMANDS: [&str; ").unwrap();
    let (count, list) = list.split_once("] = [").unwrap();
    let (list, _) = list.split_once("];").unwrap();
    let names: Vec<&str> = list
        .split(',')
        .map(|name| name.trim().trim_matches('"'))
        .filter(|name| !name.is_empty())
        .collect();
    assert_eq!(names.len(), count.parse::<usize>().unwrap());
    assert!(!names.is_empty());
    names
}

fn assert_it_may_call_nothing(editor: &As) {
    let others = ["plugin:app|version", "plugin:event|listen"];
    let windows = [
        "plugin:window|close",
        "plugin:window|create",
        "plugin:webview|reparent",
    ];
    for command in commands().into_iter().chain(others).chain(windows) {
        for origin in [PAGE_ORIGIN, EDITOR_ORIGIN] {
            let refused =
                call(editor, origin, command, json!({})).expect_err("the editor calls nothing");
            assert!(
                refused.contains("not allowed"),
                "{command} {origin}: {refused}"
            );
        }
    }
}

#[test]
fn every_command_is_refused_from_the_editor_view() {
    let (_app, page, editor) = app_with_an_editor();
    assert!(editor.0.label().starts_with("editor-"));
    assert_it_may_call_nothing(&editor);
    for command in commands() {
        let answer = call(&page, PAGE_ORIGIN, command, json!({}));
        let answer = answer.err().unwrap_or_default();
        assert!(!answer.contains("not allowed"), "{command}: {answer}");
    }
}

#[test]
fn a_view_is_covered_placed_and_taken_out_and_each_has_its_own_label() {
    let app = mock_builder()
        .build(tauri::generate_context!(test = true))
        .unwrap();
    WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
        .build()
        .unwrap();
    let address = url(&format!("{EDITOR_ORIGIN}/"));
    let first = open(app.handle(), address.clone(), 41001, false).unwrap();
    let second = open(app.handle(), address, 41001, false).unwrap();
    let label = first.view.label().to_owned();
    assert_ne!(label, second.view.label());
    assert_eq!(first.place([f64::NAN; 4], 600.0, true), Ok(()));
    assert_eq!(
        first.place([f64::NAN; 4], 600.0, false),
        Err("editor_rect_invalid")
    );
    assert_eq!(first.place([0.0, 0.0, 10.0, 10.0], 600.0, false), Ok(()));
    assert_eq!(first.focus(), Ok(()));
    assert_eq!(first.close(), Ok(()));
    assert!(app.get_webview(&label).is_none());
}

#[test]
fn a_view_whose_pages_cannot_be_held_to_a_closed_network_is_not_opened() {
    let (app, _page, _editor) = app_with_an_editor();
    let address = url(&format!("{EDITOR_ORIGIN}/"));
    let before = app.webviews().len();
    let refused = open(app.handle(), address, 41001, true).map(drop);
    assert_eq!(refused, Err("editor_network_unheld"));
    assert_eq!(app.webviews().len(), before);
}

#[test]
fn the_page_commands_still_answer_with_an_editor_beside_the_page() {
    let (_app, page, _editor) = app_with_an_editor();
    let menu = call(
        &page,
        PAGE_ORIGIN,
        "terminal_menu",
        json!({ "view": 1, "x": -1.0, "y": 0.0 }),
    );
    assert_eq!(menu.unwrap_err(), "\"terminal_menu_point_invalid\"");
    assert_eq!(
        call(
            &page,
            PAGE_ORIGIN,
            "window_theme",
            json!({ "choice": "dark" })
        ),
        Ok(())
    );
}

#[test]
fn the_window_is_still_found_to_tell_whether_it_is_focused() {
    let (app, _page, _editor) = app_with_an_editor();
    assert!(crate::notify::focused(app.handle()).is_some());
}

#[test]
fn no_command_takes_a_type_that_stops_working_beside_an_editor() {
    let sources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut read = 0;
    for entry in std::fs::read_dir(sources).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|extension| extension != "rs") {
            continue;
        }
        read += 1;
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(": WebviewWindow"), "{}", path.display());
    }
    assert!(read > 5);
}

#[test]
fn the_editor_loads_only_its_server_and_its_webview_hosts() {
    let server = url("http://127.0.0.1:41000/?workspace=x");
    let host = "0".repeat(51) + "v";
    let allowed = |next: &str| may_load(&url(next), &server, 41001);
    assert!(allowed("http://127.0.0.1:41000/stable/out/x.js"));
    assert!(allowed(&format!(
        "http://{host}.localhost:41001/index.html"
    )));
    for refused in [
        "https://127.0.0.1:41000/",
        "http://127.0.0.1:41002/",
        "http://localhost:41000/",
        "http://user@127.0.0.1:41000/",
        "http://:secret@127.0.0.1:41000/",
        "file:///etc/passwd",
        "https://example.com/",
        &format!("http://{host}.localhost:41000/"),
        &format!("http://{}.localhost:41001/", "0".repeat(51)),
        &format!("http://{}w.localhost:41001/", "0".repeat(51)),
        &format!("http://{host}.example.com:41001/"),
    ] {
        assert!(!allowed(refused), "{refused}");
    }
}

#[test]
fn a_link_reaches_the_browser_only_over_http_and_once_a_second() {
    let last = Mutex::new(None);
    let start = Instant::now();
    let goes = |next: &str, at: Duration| link(&url(next), &last, start + at);
    assert_eq!(goes("file:///etc/passwd", Duration::ZERO), None);
    assert_eq!(goes("vscode://x/y", Duration::ZERO), None);
    assert_eq!(
        goes("https://example.com/a b", Duration::ZERO).as_deref(),
        Some("https://example.com/a%20b")
    );
    assert_eq!(
        goes("http://example.com/", Duration::from_millis(999)),
        None
    );
    assert!(goes("http://example.com/", Duration::from_secs(1)).is_some());
}

#[test]
fn the_view_sits_on_its_box_below_the_title_bar() {
    let at = |viewport, height| bounds([240.0, 120.0, 640.0, 420.0], viewport, height);
    assert_eq!(at(608.0, 640.0), Ok([240.0, 152.0, 640.0, 420.0]));
    assert_eq!(at(640.0, 640.0), Ok([240.0, 120.0, 640.0, 420.0]));
    assert_eq!(at(650.0, 640.0), Ok([240.0, 120.0, 640.0, 420.0]));
    for rect in [
        [f64::NAN, 0.0, 1.0, 1.0],
        [0.0, 0.0, -1.0, 1.0],
        [0.0, 0.0, 1.0, 2e9],
    ] {
        assert_eq!(bounds(rect, 600.0, 640.0), Err("editor_rect_invalid"));
    }
    assert_eq!(bounds([0.0; 4], 0.0, 640.0), Err("editor_rect_invalid"));
}

#[test]
fn a_view_in_its_own_window_is_the_same_view_with_no_more_rights_and_returns() {
    let (app, _page, view) = app_and_view();
    let label = view.label().to_owned();
    let own = view.move_out("Shop IDE", None, |_| {}).unwrap();
    let held = app.get_window(own.window.label()).expect("its window");
    assert_ne!(held.label(), PAGE);
    let labels = |window: &Window<MockRuntime>| -> Vec<String> {
        let views = window.webviews();
        views.iter().map(|view| view.label().to_owned()).collect()
    };
    assert_eq!(
        labels(&held),
        std::slice::from_ref(&label),
        "the window holds no page of ours"
    );
    assert_it_may_call_nothing(&As(view.view.clone()));
    assert_eq!(own.forward("Shop IDE"), Ok(()));
    assert_eq!(view.move_home(), Ok(()));
    assert_eq!(own.shut(), Ok(()));
    let back = app
        .get_webview(&label)
        .expect("the view outlives the window");
    assert_eq!(back.window().label(), PAGE);
    assert_it_may_call_nothing(&As(back));
}

/// A window of 800 by 600 inside, under a title bar of 28.
struct Titled;

impl Measured for Titled {
    fn scale_factor(&self) -> tauri::Result<f64> {
        Ok(2.0)
    }

    fn outer_position(&self) -> tauri::Result<PhysicalPosition<i32>> {
        Ok(PhysicalPosition::new(100, 80))
    }

    fn inner_size(&self) -> tauri::Result<PhysicalSize<u32>> {
        Ok(PhysicalSize::new(1600, 1200))
    }

    fn is_fullscreen(&self) -> tauri::Result<bool> {
        Ok(false)
    }
}

#[test]
fn a_window_is_remembered_by_the_size_it_is_opened_with_again() {
    let last = Mutex::new(None);
    let frame = note(&Titled, &last).expect("a place");
    assert_eq!(frame.area(), [50.0, 40.0, 800.0, 600.0]);
}
