mod editor_commands;
#[cfg(target_os = "macos")]
mod editor_view;
#[cfg(target_os = "linux")]
mod gtk_dialogs;
#[cfg(any(target_os = "linux", all(test, unix)))]
mod gtk_picks;
#[cfg(test)]
#[path = "../../../crates/test_support/host_binary/mod.rs"]
mod host_binary;
mod link;
mod notify;
mod terminal_commands;
mod terminal_look;
mod terminal_menu;
mod terminals;
mod updates;
mod window_theme;

use std::borrow::Cow;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use tauri::http::header::{CONTENT_SECURITY_POLICY, CONTENT_TYPE};
use tauri::http::{HeaderValue, Request, Response};
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};

use host_client::feed::Feed;
use host_client::session::{Phase, Session, Timing};
use updates::{Updates, dialog, host_version};

/// The policy the plugin worker's script is served under: its own script from the app and
/// nothing else, so the worker reaches no network (the IPC endpoint included), starts no
/// worker and evaluates no string. A worker takes the policy of its own response, not the page's.
const PLUGIN_WORKER_CSP: &str =
    "default-src 'none'; script-src 'self'; connect-src 'none'; worker-src 'none'; base-uri 'none'";

/// The host daemon the shell reaches, taken out and dropped when the app exits.
struct Host(Arc<Mutex<Option<link::Sidecar>>>);

/// Probes the host and reports the link to the page: `state`, `connected` and `failure`.
#[tauri::command]
async fn shell_status(
    session: tauri::State<'_, Session>,
    updates: tauri::State<'_, Updates>,
) -> Result<Value, String> {
    Ok(updates.link(session.status().await))
}

/// Starts the engine when none runs. The page's link tells how that goes.
#[tauri::command]
async fn engine_start(updates: tauri::State<'_, Updates>) -> Result<(), String> {
    updates.start_engine().map_err(str::to_owned)
}

/// Runs one host call of a plugin, the plugin and the phase named by the page's runner.
/// Output: `reply` and `uncertain`, as [`Session::call`].
#[tauri::command]
async fn host_call(
    app: tauri::AppHandle,
    session: tauri::State<'_, Session>,
    plugin: String,
    phase: String,
    capability: String,
    input: Value,
    page: u64,
) -> Result<Value, String> {
    let phase = Phase::of(&phase).ok_or("phase_unknown")?;
    if !session.admit(&plugin, page).await {
        return Err("page_closed".to_owned());
    }
    let answer = session.call(&plugin, phase, &capability, &input).await;
    let editor = app.state::<editor_commands::Editor>();
    let answer = editor.asked(&capability, &input, answer, &session);
    Ok(app.state::<Updates>().answered(&capability, &input, answer))
}

/// Answers the owner's sheet for one held call, as [`Session::settle`].
#[tauri::command]
async fn owner_answer(
    session: tauri::State<'_, Session>,
    updates: tauri::State<'_, Updates>,
    editor: tauri::State<'_, editor_commands::Editor>,
    ticket: u64,
    approve: bool,
    key: Option<String>,
) -> Result<Value, String> {
    let key = key.map(zeroize::Zeroizing::new);
    let (session, updates) = (&session, &updates);
    let settle = |approve| async move {
        let answer = session.settle(ticket, approve, key).await;
        updates.settled(ticket, approve, answer)
    };
    Ok(editor.settle(ticket, approve, settle).await)
}

/// Shows the folder dialog for one held call, as [`Session::choose`].
#[tauri::command]
async fn owner_choose(session: tauri::State<'_, Session>, ticket: u64) -> Result<Value, String> {
    Ok(session.choose(ticket).await)
}

/// Ends a plugin's waiting calls and, with `release`, its session.
#[tauri::command]
async fn session_close(
    session: tauri::State<'_, Session>,
    plugin: String,
    release: bool,
    page: u64,
) -> Result<(), String> {
    match release {
        true => session.release(&plugin, page).await,
        false => session.cancel(&plugin),
    }
    Ok(())
}

/// Reads what is new for the watched kinds, as [`Feed::pull`].
#[tauri::command]
async fn session_feed(
    session: tauri::State<'_, Session>,
    feed: tauri::State<'_, Feed>,
    updates: tauri::State<'_, Updates>,
    watches: Value,
) -> Result<Value, String> {
    let (watches, asked) = Updates::watched(watches);
    let mut found = feed.pull(&session, &watches).await?;
    updates.redraw(&mut found, asked);
    found["link"] = updates.link(found["link"].take());
    Ok(found)
}

/// Gives back the sessions of the pages a loading window replaces. Input: the app, whose
/// session is not yet managed on the first load.
fn forget_pages(app: tauri::AppHandle) {
    let Some(session) = app.try_state::<Session>() else {
        return;
    };
    let left = session.forget_pages();
    tauri::async_runtime::spawn(async move { app.state::<Session>().end_all(left).await });
}

/// The session store over a started link and the host process it watches.
fn session_over(link: &link::Link, host: Arc<Mutex<Option<link::Sidecar>>>) -> Session {
    let endpoint = match link {
        link::Link::Serving(endpoint) => Ok(endpoint.clone()),
        link::Link::Failed(reason) => Err(reason.clone()),
    };
    let exited = move || {
        host.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .is_some_and(link::Sidecar::exited)
    };
    let session = Session::new(endpoint, Box::new(exited), Timing::default());
    #[cfg(target_os = "linux")]
    let session = session.with_picker(Arc::new(gtk_dialogs::folder));
    session
}

/// Sets the plugin worker policy on every response that is not the HTML page, replacing any
/// policy it had. The page keeps the policy of its own response. Inputs: the request and its
/// response. Output: none.
fn secure(_request: Request<Vec<u8>>, response: &mut Response<Cow<'static, [u8]>>) {
    let page = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"));
    if page {
        return;
    }
    response.headers_mut().insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(PLUGIN_WORKER_CSP),
    );
    assert_eq!(
        response
            .headers()
            .get_all(CONTENT_SECURITY_POLICY)
            .iter()
            .count(),
        1,
        "a served script carries exactly one policy"
    );
}

/// Starts the host daemon as a sidecar, then opens the window. On exit the sidecar is dropped,
/// which stops the host only where it cannot outlive the window. A host that does not start does not end the shell: the window opens and its page shows
/// the reason through the status command.
/// Output: the process exit code.
fn main() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            shell_status,
            engine_start,
            host_call,
            session_close,
            session_feed,
            owner_answer,
            owner_choose,
            terminal_commands::terminal_open,
            terminal_commands::terminal_plan,
            terminal_commands::terminal_place,
            terminal_commands::terminal_ask,
            terminal_commands::terminal_send,
            terminal_commands::terminal_close,
            terminal_commands::terminal_list,
            terminal_menu::terminal_menu,
            terminal_look::terminal_fonts,
            terminal_look::terminal_style,
            terminal_look::terminal_input,
            window_theme::window_theme,
            editor_commands::editor_ask,
            editor_commands::editor_open,
            editor_commands::editor_place,
            editor_commands::editor_window,
            editor_commands::editor_leave
        ])
        .manage(terminal_menu::MenuTarget::default())
        .manage(terminal_look::Look::default())
        .on_menu_event(terminal_menu::chosen)
        .on_page_load(|webview, load| {
            if load.event() == tauri::webview::PageLoadEvent::Started {
                native_terminal::host::window_gone(webview.app_handle(), webview.label());
                if webview.label() == "main" {
                    let app = webview.app_handle().clone();
                    forget_pages(app.clone());
                    tauri::async_runtime::spawn(async move {
                        if let Some(editor) = app.try_state::<editor_commands::Editor>() {
                            editor.leave();
                        }
                    });
                }
            }
        })
        .setup(|app| {
            #[cfg(windows)]
            native_terminal::host::mark_main();
            let start = || link::open(std::env::current_exe());
            let (sidecar, link) = host_version::settle(start(), dialog::stop_agents, start);
            let host = Arc::new(Mutex::new(sidecar));
            app.manage(Updates::over(app.handle().clone()));
            if matches!(link, link::Link::Failed(_)) {
                updates::offer_without_host(app.handle().clone());
            }
            app.manage(editor_commands::Editor::new(
                app.handle(),
                session_over(&link, Arc::clone(&host)),
            ));
            #[cfg(target_os = "macos")]
            editor_commands::follow(app.handle());
            app.manage(session_over(&link, Arc::clone(&host)));
            app.manage(Host(host));
            app.manage(Feed::default());
            app.manage(Arc::new(terminals::Terminals::default()));
            notify::follow(app.handle().clone());
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("CrazyAgent")
                .inner_size(1180.0, 800.0)
                .min_inner_size(760.0, 560.0)
                .on_web_resource_request(secure)
                .build()?;
            #[cfg(target_os = "macos")]
            app.get_webview("main").ok_or("page_missing")?.set_focus()?;
            Ok(())
        });
    #[cfg(target_os = "macos")]
    let builder = builder.on_web_content_process_terminate(|view| {
        editor_commands::view_ended(view.app_handle(), view.label());
    });
    let app = builder
        .build(tauri::generate_context!())
        .expect("the shell builds");
    app.run(|handle, event| {
        #[cfg(target_os = "macos")]
        if let RunEvent::WindowEvent {
            label,
            event: WindowEvent::Focused(true),
            ..
        } = &event
            && label == "main"
        {
            editor_commands::main_has_keys(handle);
        }
        if let RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } = &event
            && label == "main"
            && !handle.state::<editor_commands::Editor>().none_loaded()
        {
            api.prevent_close();
            let app = handle.clone();
            editor_commands::before_end(handle, move |may| {
                if may {
                    app.exit(0);
                }
            });
        }
        if !matches!(event, RunEvent::Exit) {
            return;
        }
        #[cfg(target_os = "macos")]
        editor_commands::remember_windows(handle);
        native_terminal::host::leave();
        if let Some(host) = handle.try_state::<Host>() {
            drop(host.0.lock().expect("the host slot is not poisoned").take());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn served(content_type: &str) -> Response<Cow<'static, [u8]>> {
        let request = Request::builder()
            .uri("tauri://localhost/x")
            .body(Vec::new())
            .unwrap();
        let mut response = Response::builder()
            .header(CONTENT_TYPE, content_type)
            .header(CONTENT_SECURITY_POLICY, "default-src 'self'")
            .body(Cow::Borrowed(&b""[..]))
            .unwrap();
        secure(request, &mut response);
        response
    }

    fn policies(response: &Response<Cow<'static, [u8]>>) -> Vec<String> {
        response
            .headers()
            .get_all(CONTENT_SECURITY_POLICY)
            .iter()
            .map(|value| value.to_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_served_script_carries_exactly_the_plugin_worker_policy() {
        for kind in [
            "text/javascript",
            "application/javascript",
            "application/octet-stream",
        ] {
            assert_eq!(policies(&served(kind)), [PLUGIN_WORKER_CSP], "{kind}");
        }
    }

    #[test]
    fn the_page_may_call_no_updater_command() {
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(tauri::generate_context!(test = true))
            .unwrap();
        let window = WebviewWindowBuilder::new(&app, "main", WebviewUrl::default())
            .build()
            .unwrap();
        for command in ["check", "download", "install", "download_and_install"] {
            let request = tauri::webview::InvokeRequest {
                cmd: format!("plugin:updater|{command}"),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: tauri::ipc::InvokeBody::default(),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            };
            let refused = tauri::test::get_ipc_response(&window, request)
                .expect_err("the command is refused")
                .to_string();
            assert!(refused.contains("not allowed"), "{command}: {refused}");
        }
    }

    #[test]
    fn the_page_keeps_its_own_policy() {
        assert_eq!(
            policies(&served("text/html; charset=utf-8")),
            ["default-src 'self'"]
        );
    }

    #[test]
    fn the_worker_policy_refuses_every_reach_out_of_the_worker() {
        for directive in [
            "default-src 'none'",
            "connect-src 'none'",
            "worker-src 'none'",
            "script-src 'self'",
        ] {
            assert!(PLUGIN_WORKER_CSP.split("; ").any(|part| part == directive));
        }
        assert!(!PLUGIN_WORKER_CSP.contains("ipc"));
        assert!(!PLUGIN_WORKER_CSP.contains("unsafe"));
    }
}
