use native_terminal::host::Command;
use tauri::{WebviewUrl, WebviewWindowBuilder};

use super::*;

#[test]
fn the_menu_reads_as_244s_copy_entries_then_paste_and_jump() {
    let words: Vec<&str> = ENTRIES.iter().map(|entry| entry.1).collect();
    assert_eq!(words, ["Copy", "Copy output", "Paste", "Jump to latest"]);
    for (id, _, ask) in ENTRIES {
        assert!(id.starts_with("terminal-menu-"), "{id}");
        assert!(calls_for(ask).is_some(), "{ask}");
    }
}

#[test]
fn a_pick_acts_once_on_the_view_the_menu_opened_for() {
    let target = MenuTarget::default();
    assert!(target.pick("terminal-menu-paste").is_none(), "no menu");
    target.keep("main", 7);
    assert!(target.pick("quit").is_none(), "another menu's entry");
    let (window, view, calls) = target.pick("terminal-menu-paste").expect("a pick");
    assert_eq!((window.as_str(), view), ("main", 7));
    assert!(matches!(
        calls.as_slice(),
        [Command::Focus, Command::PasteClipboard, Command::Focus]
    ));
    assert!(target.pick("terminal-menu-paste").is_none(), "only once");
}

#[test]
fn each_entry_makes_its_own_call() {
    let call = |id| {
        let target = MenuTarget::default();
        target.keep("main", 1);
        target.pick(id).expect("a pick").2
    };
    assert!(matches!(
        call("terminal-menu-copy")[1],
        Command::Copy(false)
    ));
    assert!(matches!(
        call("terminal-menu-output")[1],
        Command::Copy(true)
    ));
    assert!(matches!(call("terminal-menu-jump")[1], Command::Jump));
}

#[test]
fn no_ask_carries_text_to_type() {
    for ask in ["focus", "copy", "output", "paste", "jump"] {
        let calls = calls_for(ask).expect(ask);
        assert!(!calls.iter().any(|call| matches!(call, Command::Paste(_))));
    }
    for ask in ["", "Paste", "paste:ls", "seed", "close"] {
        assert!(calls_for(ask).is_none(), "{ask}");
    }
}

#[test]
fn a_point_off_the_page_opens_no_menu() {
    assert!(point(0.0, 10.5).is_ok());
    for (x, y) in [
        (f64::NAN, 1.0),
        (1.0, f64::INFINITY),
        (-1.0, 1.0),
        (1.0, 1e9),
    ] {
        assert_eq!(point(x, y), Err("terminal_menu_point_invalid"));
    }
}

#[test]
fn only_the_shells_own_webview_may_ask_for_the_menu() {
    let app = tauri::test::mock_builder()
        .invoke_handler(tauri::generate_handler![terminal_menu])
        .manage(MenuTarget::default())
        .build(tauri::generate_context!(test = true))
        .unwrap();
    let refusal = |label: &str| {
        let window = WebviewWindowBuilder::new(&app, label, WebviewUrl::default())
            .build()
            .unwrap();
        let request = tauri::webview::InvokeRequest {
            cmd: "terminal_menu".into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: if cfg!(windows) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: serde_json::json!({ "view": 1, "x": -1.0, "y": 0.0 }).into(),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.to_string(),
        };
        tauri::test::get_ipc_response(&window, request)
            .expect_err("no menu opens")
            .to_string()
    };
    assert!(refusal("main").contains("terminal_menu_point_invalid"));
    assert!(refusal("other").contains("not allowed"));
}

#[test]
fn paste_is_offered_only_where_typing_reaches_the_program() {
    let asks = |typing| entries(typing).map(|entry| entry.2).collect::<Vec<_>>();
    assert_eq!(asks(true), ["copy", "output", "paste", "jump"]);
    assert_eq!(asks(false), ["copy", "output", "jump"]);
}
