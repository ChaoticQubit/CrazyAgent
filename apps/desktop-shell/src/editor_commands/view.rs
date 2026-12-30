//! How an editor is opened and closed in the main window and moved to one of its own, and the app
//! menu while one is shown.

use std::fs::File;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use host_client::session::{Lost, Phase};
use kernel_processes::host_root::host_data_root_from;
use serde_json::{Value, json};
use tauri::menu::{Menu, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Manager, Runtime, Url, Wry};
use zeroize::Zeroizing;

use super::keeper::{Pane, Window, all_saved};
use super::{Editor, ends, refusal, seats};
use crate::editor_view::frame::Frame;
use crate::editor_view::{self, EditorView, Heard, OwnWindow};
use crate::updates::dialog;

/// The characters of one launch's token.
const TOKEN_CHARS: usize = 64;
/// How long a start is waited for, over the host's own limit on one start.
const START_WAIT: Duration = Duration::from_secs(120);
/// The pause before asking again whether a start has ended.
const START_PAUSE: Duration = Duration::from_millis(500);
/// How often the servers of the loaded views are kept from idling.
const BEAT: Duration = Duration::from_secs(60);
/// How long the editors are asked whether they hold unsaved files before the owner is.
const SAVED_WAIT: Duration = Duration::from_secs(2);
/// The file of a project's editor folder that keeps where its editor's own window was.
const FRAME_FILE: &str = "window.json";
/// The pause before looking again at views another thread changes.
const LOADED_PAUSE: Duration = Duration::from_millis(20);

/// What the editor view is opened on.
pub(super) struct Workbench {
    pub(super) address: Url,
    pub(super) webview_port: u16,
    /// Whether its pages are held to a network that is not open.
    pub(super) held: bool,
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
        held: reply["network_open"] != true,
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

impl Pane for EditorView<Wry> {
    fn label(&self) -> String {
        self.label().to_owned()
    }
    fn place(&self, rect: [f64; 4], viewport: f64, covered: bool) -> Result<(), &'static str> {
        self.place(rect, viewport, covered)
    }
    fn focus(&self) -> Result<(), &'static str> {
        self.focus()
    }
    fn load(&self, address: &Url) -> Result<(), &'static str> {
        self.load(address)
    }
    fn close(self) -> Result<(), &'static str> {
        self.close()
    }
}

/// The app's main window.
pub(super) struct Shell(pub(super) AppHandle);

/// A project's own editor window and the file that keeps its place, if there is one.
pub(super) struct Apart {
    window: OwnWindow<Wry>,
    file: Option<PathBuf>,
}

/// Has the keeper follow what the owner does to a project's own window. Inputs: the app, the
/// project and what they did. The main thread calls it and is not kept waiting.
fn follow_window(app: &AppHandle, project: &str, heard: Heard) {
    if heard == Heard::Keys
        && let Some(editor) = app.try_state::<Editor>()
    {
        editor.keeper.has_keys(Some(project));
    }
    let (app, project) = (app.clone(), project.to_owned());
    tauri::async_runtime::spawn(async move {
        let Some(editor) = app.try_state::<Editor>() else {
            return;
        };
        match heard {
            Heard::Keys => editor.keeper.keys_moved(),
            Heard::Close => editor.keeper.come_home(&project),
        }
    });
}

impl Window for Shell {
    type View = EditorView<Wry>;
    type Apart = Apart;
    fn open(&self, found: &Workbench) -> Result<Self::View, &'static str> {
        let (address, app) = (found.address.clone(), self.0.clone());
        let view = editor_view::open(&app, address.clone(), found.webview_port, found.held)?;
        tauri::async_runtime::spawn(async move {
            if let Some(editor) = app.try_state::<Editor>() {
                editor.keeper.follow(&address, || editor.look()).await;
            }
        });
        Ok(view)
    }
    fn menu(&self, editor: bool) {
        set_menu(&self.0, editor);
    }
    fn move_out(
        &self,
        project: &str,
        title: &str,
        view: &Self::View,
    ) -> Result<Apart, &'static str> {
        let root = host_data_root_from(|name| std::env::var_os(name));
        let file = root.map(|root| root.join("ide/project").join(project).join(FRAME_FILE));
        let last = file.as_deref().and_then(Frame::read);
        let (app, project) = (self.0.clone(), project.to_owned());
        let heard = move |heard| follow_window(&app, &project, heard);
        let window = view.move_out(title, last, heard)?;
        Ok(Apart { window, file })
    }
    fn keyed(&self, apart: Option<&Apart>) -> bool {
        match apart {
            Some(apart) => apart.window.focused(),
            None => crate::notify::focused(&self.0) == Some(true),
        }
    }
    fn forward(&self, apart: &Apart, title: &str) -> Result<(), &'static str> {
        apart.window.forward(title)
    }
    fn move_home(&self, view: &Self::View) -> Result<(), &'static str> {
        view.move_home()
    }
    fn remember(&self, apart: &Apart) {
        let kept = apart.window.frame().zip(apart.file.as_deref());
        if let Some(Err(error)) = kept.map(|(frame, file)| frame.write(file)) {
            eprintln!("editor_frame_unwritten {error}");
        }
    }
    fn shut(&self, apart: Apart) {
        if let Err(code) = apart.window.shut() {
            eprintln!("{code}");
        }
    }
}

impl Editor {
    /// Opens the editor of the project whose tab the owner entered. One that is loaded can be
    /// shown at once; whether its server still runs is asked after that, and a view without one
    /// is taken out, so the page opens the editor anew.
    pub(super) async fn open(&self, project: &str) -> Result<(), String> {
        if !self.keeper.enter(project) {
            return self.bring(project).await;
        }
        let (app, project) = (self.app.clone(), project.to_owned());
        tauri::async_runtime::spawn(async move {
            let editor = app.state::<Self>();
            let ask = |phase, action| editor.ask(phase, action);
            editor.keeper.beat(ask, Some(&project)).await;
            if editor.keeper.holds(&project)
                && let Err(code) = editor.bring(&project).await
            {
                eprintln!("editor_not_told_of_agents {code}");
            }
        });
        Ok(())
    }

    async fn bring(&self, project: &str) -> Result<(), String> {
        let root =
            host_data_root_from(|name| std::env::var_os(name)).ok_or("editor_state_unavailable")?;
        let ask = |phase, action| self.ask(phase, action);
        self.keeper
            .open(ask, project, &root, START_WAIT, START_PAUSE)
            .await
    }

    /// Gives a project's open editor a window of its own, titled with the project's name, or
    /// brings that window forward.
    pub(super) async fn move_out(&self, project: &str) -> Result<(), String> {
        let reply = self.ask(Phase::Render, json!({ "do": "seats" })).await;
        let open = reply.ok().and_then(|reply| seats(&reply).ok());
        let named = open.as_ref().and_then(|open| {
            let mut open = open["open"].as_array()?.iter();
            open.find(|each| each["project"] == project)?["name"].as_str()
        });
        let title = named.map_or("IDE".to_owned(), |name| format!("{name} IDE"));
        Ok(self.keeper.move_out(project, title.trim())?)
    }

    /// Closes a project's editor, its view and its server, unless the owner keeps it when
    /// asked. Output: the host's reply, or that the editor still runs.
    pub(super) async fn close(&self, project: &str) -> Result<Value, String> {
        let ask = |phase, action| self.ask(phase, action);
        let saved = all_saved(ask, &[project.to_owned()]).await;
        let asking = Arc::clone(&self.asking);
        let question = move || {
            let _one = asking.alone();
            dialog::lose_unsaved(false)
        };
        if !saved && !tokio::task::spawn_blocking(question).await.unwrap_or(false) {
            return Ok(json!({ "running": true }));
        }
        let stop = json!({ "do": "stop", "project": project });
        let stopped = self.ask(Phase::Act, stop).await;
        self.keeper.drop_view(project);
        stopped.map_err(|lost| lost.code().to_owned())
    }

    /// Whether a change that would end editors may go to the host. Inputs: the change and the
    /// name of its project when it is known.
    pub(super) async fn may_change(&self, change: &ends::Change, name: Option<String>) -> bool {
        let loaded = loop {
            match self.keeper.loaded() {
                Some(loaded) => break loaded,
                None => tokio::time::sleep(LOADED_PAUSE).await,
            }
        };
        let ask = |phase, action| self.ask(phase, action);
        ends::may(change, &loaded, ask, |every| async move {
            let asking = Arc::clone(&self.asking);
            let question = move || {
                let _one = asking.alone();
                dialog::ends_unsaved(every, name.as_deref())
            };
            tokio::task::spawn_blocking(question).await.unwrap_or(false)
        })
        .await
    }

    /// Keeps the servers of the loaded views from idling for as long as the app runs.
    pub(super) async fn keep(&self) {
        loop {
            tokio::time::sleep(BEAT).await;
            self.look().await;
        }
    }

    /// Keeps the servers of the loaded views from idling, and takes out the views whose server
    /// is gone.
    pub(super) async fn look(&self) {
        self.keeper
            .beat(|phase, action| self.ask(phase, action), None)
            .await;
    }

    /// Whether every loaded editor may close. It asks the owner unless each is known to hold
    /// nothing unsaved, and must not run on the main thread.
    pub(super) fn may_all_close(&self) -> bool {
        let loaded = loop {
            match self.keeper.loaded() {
                Some(loaded) => break loaded,
                None => std::thread::sleep(LOADED_PAUSE),
            }
        };
        let ask = |phase, action| self.ask(phase, action);
        let asked = async { tokio::time::timeout(SAVED_WAIT, all_saved(ask, &loaded)).await };
        tauri::async_runtime::block_on(asked).unwrap_or(false) || dialog::lose_unsaved(true)
    }
}
