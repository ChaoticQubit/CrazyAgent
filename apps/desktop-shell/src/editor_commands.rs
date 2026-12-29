//! The page's commands for the project editor. The page names a project and where its box is;
//! the address, the token and the host's file paths stay in the shell.

use std::fs::File;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use host_client::session::{Lost, Phase, Session, State as Link};
use serde_json::{Map, Value, json};
use tauri::{AppHandle, State, Url};
use zeroize::Zeroizing;

/// The plugin the editor's host session is opened as.
const PLUGIN: &str = "ide-ui";
/// The characters of one launch's token.
const TOKEN_CHARS: usize = 64;
/// The longest refusal or state word the page is given.
const CODE_BYTES_MAX: usize = 64;
/// The longest project id.
const PROJECT_BYTES_MAX: usize = 128;
/// How long a start is waited for, over the host's own limit on one start.
const START_WAIT: Duration = Duration::from_secs(120);
/// The pause before asking again whether a start has ended.
const START_PAUSE: Duration = Duration::from_secs(1);
/// The fields of the host's state reply the page is given.
const SHOWN: [&str; 6] = ["state", "bytes", "total", "version", "code", "running"];

/// What the editor view is opened on.
struct Workbench {
    address: Url,
    webview_port: u16,
}

/// The loopback address, token and workspace of an opened editor, checked. Inputs: the host's
/// reply and the host's state root, which the token and workspace files must be inside.
///
/// # Errors
///
/// `editor_address_refused`, `editor_token_unreadable` or `editor_workspace_refused`.
fn workbench(reply: &Value, root: &Path) -> Result<Workbench, &'static str> {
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

/// Whether a text has the shape of a fixed code or state word.
fn word(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= CODE_BYTES_MAX
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// The host's refusal in a reply, if it has one.
fn refusal(reply: &Value) -> Result<(), String> {
    match reply.get("refused") {
        None => Ok(()),
        Some(code) => Err(code
            .as_str()
            .filter(|code| word(code))
            .unwrap_or("editor_reply_malformed")
            .to_owned()),
    }
}

/// The part of the host's state reply the page may have.
///
/// # Errors
///
/// The host's refusal code, or `editor_reply_malformed` for a word of the wrong shape.
fn public(reply: Value) -> Result<Value, String> {
    refusal(&reply)?;
    let mut shown = Map::new();
    for name in SHOWN {
        let Some(value) = reply.get(name) else {
            continue;
        };
        let plain = match value {
            Value::Bool(_) | Value::Number(_) => true,
            Value::String(text) => name == "version" || word(text),
            _ => false,
        };
        if !plain {
            return Err("editor_reply_malformed".to_owned());
        }
        shown.insert(name.to_owned(), value.clone());
    }
    Ok(Value::Object(shown))
}

/// Starts a project's editor and waits for it. The host answers no request that runs longer
/// than its limit on one, while a start may take longer: a lost answer to `open` is followed
/// by `touch`, which waits for the start to end, and then by one more `open` of the running
/// editor. Inputs: how to ask the host, the project, how long to wait and the pause between
/// tries. Output: the reply to `open`.
///
/// # Errors
///
/// The host's refusal code, `editor_server_start_failed` for a start that left no editor, or
/// `editor_host_unanswered`.
async fn started<F, Fut>(
    ask: F,
    project: &str,
    within: Duration,
    pause: Duration,
) -> Result<Value, String>
where
    F: Fn(Phase, Value) -> Fut,
    Fut: Future<Output = Result<Value, Lost>>,
{
    let deadline = Instant::now() + within;
    let open = || ask(Phase::Act, json!({ "do": "open", "project": project }));
    let mut reply = open().await;
    loop {
        match reply {
            Ok(found) => return refusal(&found).map(|()| found),
            Err(Lost::NoFrame(_) | Lost::NotSent("host_unanswered")) => {}
            Err(lost) => return Err(lost.code().to_owned()),
        }
        loop {
            if Instant::now() >= deadline {
                return Err("editor_host_unanswered".to_owned());
            }
            tokio::time::sleep(pause).await;
            match ask(Phase::Render, json!({ "do": "touch", "project": project })).await {
                Ok(found) => {
                    refusal(&found)?;
                    if found["running"] != true {
                        return Err("editor_server_start_failed".to_owned());
                    }
                    break;
                }
                Err(Lost::NoFrame(_) | Lost::NotSent("host_unanswered")) => {}
                Err(lost) => return Err(lost.code().to_owned()),
            }
        }
        reply = open().await;
    }
}

/// Checks a project id the page names.
fn named(project: &str) -> Result<&str, String> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
    let fits = !project.is_empty()
        && project.len() <= PROJECT_BYTES_MAX
        && !project.starts_with('.')
        && project.bytes().all(plain);
    fits.then_some(project)
        .ok_or_else(|| "editor_project_invalid".to_owned())
}

/// What the page's editor commands share: a host session of their own, so that a start that
/// outlasts one exchange marks no other call's host silent, and the one kept view.
pub struct Editor {
    host: Session,
    #[cfg(target_os = "macos")]
    views: Mutex<view::Views>,
}

/// Locks a mutex whose holder cannot leave it half written.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Editor {
    /// The commands over a host session that nothing else uses.
    pub fn new(host: Session) -> Self {
        Self {
            host,
            #[cfg(target_os = "macos")]
            views: Mutex::default(),
        }
    }

    /// Sends one action over the owner's request, waking a session an earlier loss silenced.
    async fn ask(&self, phase: Phase, action: Value) -> Result<Value, Lost> {
        if self.host.state() == Link::HostSilent {
            self.host.wake().await;
        }
        self.host
            .on_session(PLUGIN, phase, |id| {
                Zeroizing::new(format!(
                    r#"{{"op":"editor","session":"{id}","action":{action}}}"#
                ))
            })
            .await
    }
}

/// The one action the page asks of the host itself.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Where the build stands.
    State,
    /// Downloads the build unless it is there.
    Fetch,
    /// Says the shown editor is in use.
    Touch,
}

/// Where the build stands, a fetch of it, or the news that the editor is in use. Output: the
/// host's reply without any address or path.
///
/// # Errors
///
/// A fixed `editor_*` code, or the code of the lost host.
#[tauri::command]
pub async fn editor_ask(
    app: AppHandle,
    editor: State<'_, Editor>,
    action: Action,
    project: String,
) -> Result<Value, String> {
    if !cfg!(target_os = "macos") {
        return Err("editor_platform_unqualified".to_owned());
    }
    let project = named(&project)?;
    let (phase, body) = match action {
        Action::State => (Phase::Render, json!({ "do": "state", "project": project })),
        Action::Fetch => (Phase::Act, json!({ "do": "fetch" })),
        Action::Touch => (Phase::Render, json!({ "do": "touch", "project": project })),
    };
    let reply = editor
        .ask(phase, body)
        .await
        .map_err(|lost| lost.code().to_owned())?;
    let shown = public(reply)?;
    #[cfg(target_os = "macos")]
    if matches!(action, Action::Touch) && shown["running"] != true {
        editor.drop_view(&app, project);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
    Ok(shown)
}

/// Opens a project's editor in a hidden view, or keeps the one already open for it.
///
/// # Errors
///
/// A fixed `editor_*` code, or the code of the lost host.
#[tauri::command]
pub async fn editor_open(
    app: AppHandle,
    editor: State<'_, Editor>,
    project: String,
) -> Result<(), String> {
    let project = named(&project)?;
    #[cfg(target_os = "macos")]
    return editor.open(&app, project).await;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, editor, project);
        Err("editor_platform_unqualified".to_owned())
    }
}

/// Puts the editor over its box, or hides it while something covers the box. Inputs: the
/// project, the box in page pixels, the page's `innerHeight` and whether it is covered.
///
/// # Errors
///
/// `editor_view_missing` when no editor of the project is open, `editor_rect_invalid` or
/// `editor_view_failed`.
#[tauri::command]
pub async fn editor_place(
    app: AppHandle,
    editor: State<'_, Editor>,
    project: String,
    rect: [f64; 4],
    viewport: f64,
    covered: bool,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return editor.place(&app, &project, rect, viewport, covered);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, editor, project, rect, viewport, covered);
        Err("editor_platform_unqualified".to_owned())
    }
}

/// Hides the editor, kept loaded, because the owner left its tab.
///
/// # Errors
///
/// None.
#[tauri::command]
pub async fn editor_leave(app: AppHandle, editor: State<'_, Editor>) -> Result<(), String> {
    editor.leave(&app);
    Ok(())
}

impl Editor {
    /// Hides the editor and forgets that any project's was wanted.
    pub fn leave(&self, app: &AppHandle) {
        #[cfg(target_os = "macos")]
        self.hide(app);
        #[cfg(not(target_os = "macos"))]
        let _ = app;
    }
}

#[cfg(target_os = "macos")]
mod view;

#[cfg(test)]
mod tests;
