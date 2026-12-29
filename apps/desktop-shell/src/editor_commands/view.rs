//! The one editor view the shell keeps, and the app menu while it is shown.

use std::fs::File;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use host_client::session::{Lost, Phase};
use kernel_processes::host_root::host_data_root_from;
use serde_json::{Value, json};
use tauri::menu::{Menu, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Runtime, Url, Wry};
use zeroize::Zeroizing;

use super::{Editor, refusal};
use crate::editor_view::{self, EditorView};

/// The characters of one launch's token.
const TOKEN_CHARS: usize = 64;
/// How long a start is waited for, over the host's own limit on one start.
const START_WAIT: Duration = Duration::from_secs(120);
/// The pause before asking again whether a start has ended.
const START_PAUSE: Duration = Duration::from_millis(500);

/// What the editor view is opened on.
pub(super) struct Workbench {
    pub(super) address: Url,
    pub(super) webview_port: u16,
}

/// The loopback address, token and workspace of an opened editor, checked. Inputs: the host's
/// reply and the host's state root, which the token and workspace files must be inside.
///
/// # Errors
///
/// `editor_address_refused`, `editor_token_unreadable` or `editor_workspace_refused`.
pub(super) fn workbench(reply: &Value, root: &Path) -> Result<Workbench, &'static str> {
    const ADDRESS: &str = "editor_address_refused";
    const TOKEN: &str = "editor_token_unreadable";
    const WORKSPACE: &str = "editor_workspace_refused";
    let webview_port = reply["webview_port"]
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port != 0)
        .ok_or(ADDRESS)?;
    let expected = format!("http://127.0.0.1:{webview_port}");
    if reply["address"].as_str() != Some(expected.as_str()) {
        return Err(ADDRESS);
    }
    let token_file = inside(reply["token_file"].as_str(), root).ok_or(TOKEN)?;
    let mut token = Zeroizing::new(String::with_capacity(TOKEN_CHARS + 1));
    File::open(token_file)
        .and_then(|file| file.take(TOKEN_CHARS as u64 + 1).read_to_string(&mut token))
        .map_err(|_| TOKEN)?;
    if token.len() != TOKEN_CHARS || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(TOKEN);
    }
    let workspace = inside(reply["workspace"].as_str(), root).ok_or(WORKSPACE)?;
    let mut address = Url::parse(&expected).map_err(|_| ADDRESS)?;
    address
        .query_pairs_mut()
        .append_pair("tkn", &token)
        .append_pair("workspace", reply["workspace"].as_str().ok_or(WORKSPACE)?);
    assert!(workspace.is_absolute(), "a canonical path is absolute");
    Ok(Workbench {
        address,
        webview_port,
    })
}

/// The real path of a file the host named, when it is inside the state root.
fn inside(named: Option<&str>, root: &Path) -> Option<PathBuf> {
    let found = std::fs::canonicalize(named?).ok()?;
    let root = std::fs::canonicalize(root).ok()?;
    (found.is_file() && found.starts_with(root)).then_some(found)
}

/// Opens a project's editor, however long its start takes: `open` answers at once, and one
/// whose answer is lost is asked again. A start under way is asked after with `progress`
/// until it has ended, and the editor then opened. A host that no longer knows of the start
/// is asked to open once more. Inputs: how
/// to ask the host, the project, whether the owner still waits, how long to wait and the
/// pause between questions. Output: the reply to `open` that names the running editor.
///
/// # Errors
///
/// The host's refusal code, `editor_open_left` once the owner no longer waits,
/// `editor_server_start_failed` for starts that leave no editor and no code,
/// `editor_server_start_timeout` or `editor_host_unanswered` past `within`.
pub(super) async fn started<F, Fut>(
    ask: F,
    project: &str,
    wanted: impl Fn() -> bool,
    within: Duration,
    pause: Duration,
) -> Result<Value, String>
where
    F: Fn(Phase, Value) -> Fut,
    Fut: Future<Output = Result<Value, Lost>>,
{
    let deadline = Instant::now() + within;
    let mut reopened = false;
    let mut late = "editor_host_unanswered";
    loop {
        match ask(Phase::Act, json!({ "do": "open", "project": project })).await {
            Ok(found) => {
                refusal(&found)?;
                if found["starting"] != true {
                    return Ok(found);
                }
                late = "editor_server_start_timeout";
            }
            Err(Lost::NoFrame(_) | Lost::NotSent("host_unanswered")) => {
                if !wanted() {
                    return Err("editor_open_left".to_owned());
                }
                if Instant::now() >= deadline {
                    return Err(late.to_owned());
                }
                tokio::time::sleep(pause).await;
                continue;
            }
            Err(lost) => return Err(lost.code().to_owned()),
        }
        let running = loop {
            if !wanted() {
                return Err("editor_open_left".to_owned());
            }
            if Instant::now() >= deadline {
                return Err(late.to_owned());
            }
            tokio::time::sleep(pause).await;
            match ask(
                Phase::Render,
                json!({ "do": "progress", "project": project }),
            )
            .await
            {
                Ok(found) => {
                    refusal(&found)?;
                    if found["starting"] != true {
                        break found["running"] == true;
                    }
                    late = "editor_server_start_timeout";
                }
                Err(Lost::Refused(code)) => return Err(code),
                Err(_) => late = "editor_host_unanswered",
            }
        };
        if !running {
            if reopened {
                return Err("editor_server_start_failed".to_owned());
            }
            reopened = true;
        }
    }
}

/// Locks a mutex whose holder cannot leave it half written.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The one kept view and the project the owner last asked for.
#[derive(Default)]
pub struct Views {
    wanted: Option<String>,
    held: Option<Held>,
}

/// An open editor view.
struct Held {
    project: String,
    view: EditorView<Wry>,
    shown: bool,
}

/// The app menu while the editor is shown: the default one without the items whose keys the
/// editor uses, which would otherwise take them before any page.
fn editor_menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    type Item<R> = fn(&AppHandle<R>) -> tauri::Result<PredefinedMenuItem<R>>;
    let name = app.package_info().name.clone();
    let groups: [(&str, &[Item<R>]); 3] = [
        (
            &name,
            &[
                |app| PredefinedMenuItem::about(app, None, None),
                |app| PredefinedMenuItem::hide(app, None),
                |app| PredefinedMenuItem::hide_others(app, None),
                |app| PredefinedMenuItem::quit(app, None),
            ],
        ),
        (
            "Edit",
            &[
                |app| PredefinedMenuItem::cut(app, None),
                |app| PredefinedMenuItem::copy(app, None),
                |app| PredefinedMenuItem::paste(app, None),
                |app| PredefinedMenuItem::select_all(app, None),
            ],
        ),
        (
            "Window",
            &[
                |app| PredefinedMenuItem::minimize(app, None),
                |app| PredefinedMenuItem::maximize(app, None),
            ],
        ),
    ];
    let menu = Menu::new(app)?;
    for (title, items) in groups {
        let group = Submenu::new(app, title, true)?;
        for item in items {
            group.append(&item(app)?)?;
        }
        menu.append(&group)?;
    }
    Ok(menu)
}

/// Sets the editor's menu, or the default one. A menu that cannot be set leaves the one in
/// place, which costs the editor some keys and no more.
fn set_menu(app: &AppHandle, editor: bool) {
    let menu = if editor {
        editor_menu(app)
    } else {
        Menu::default(app)
    };
    if let Err(error) = menu.and_then(|menu| app.set_menu(menu).map(drop)) {
        eprintln!("editor_menu_unset {error}");
    }
}

/// Takes a view out of the window, giving the menu back if it was shown.
fn close(app: &AppHandle, held: Held) {
    if held.shown {
        set_menu(app, false);
    }
    if let Err(code) = held.view.close() {
        eprintln!("{code}");
    }
}

impl Editor {
    pub(super) async fn open(&self, app: &AppHandle, project: &str) -> Result<(), String> {
        let kept = {
            let mut views = locked(&self.views);
            views.wanted = Some(project.to_owned());
            if let Some(other) = views.held.take_if(|held| held.project != project) {
                close(app, other);
            }
            views.held.is_some()
        };
        if kept {
            let touched = self
                .ask(Phase::Render, json!({ "do": "touch", "project": project }))
                .await
                .map_err(|lost| lost.code().to_owned())?;
            if touched["running"] == true {
                return Ok(());
            }
            self.drop_view(app, project);
        }
        let ask = |phase, action| self.ask(phase, action);
        let wanted = || locked(&self.views).wanted.as_deref() == Some(project);
        let reply: Value = started(ask, project, wanted, START_WAIT, START_PAUSE).await?;
        let root =
            host_data_root_from(|name| std::env::var_os(name)).ok_or("editor_state_unavailable")?;
        let found = workbench(&reply, &root)?;
        let mut views = locked(&self.views);
        if views.wanted.as_deref() != Some(project) {
            return Err("editor_open_left".to_owned());
        }
        if views.held.is_none() {
            let view = editor_view::open(app, found.address, found.webview_port)?;
            views.held = Some(Held {
                project: project.to_owned(),
                view,
                shown: false,
            });
        }
        Ok(())
    }

    pub(super) fn place(
        &self,
        app: &AppHandle,
        project: &str,
        rect: [f64; 4],
        viewport: f64,
        covered: bool,
    ) -> Result<(), String> {
        let mut views = locked(&self.views);
        let held = views
            .held
            .as_mut()
            .filter(|held| held.project == project)
            .ok_or("editor_view_missing")?;
        held.view.place(rect, viewport, covered)?;
        if held.shown == covered {
            held.shown = !covered;
            set_menu(app, held.shown);
            if held.shown {
                held.view.focus()?;
            }
        }
        Ok(())
    }

    pub(super) fn hide(&self, app: &AppHandle) {
        let mut views = locked(&self.views);
        views.wanted = None;
        let Some(held) = views.held.as_mut() else {
            return;
        };
        if held.shown {
            held.shown = false;
            if let Err(code) = held.view.place([0.0; 4], 1.0, true) {
                eprintln!("{code}");
            }
            set_menu(app, false);
        }
    }

    pub(super) fn drop_view(&self, app: &AppHandle, project: &str) {
        let taken = locked(&self.views)
            .held
            .take_if(|held| held.project == project);
        if let Some(held) = taken {
            close(app, held);
        }
    }
}
