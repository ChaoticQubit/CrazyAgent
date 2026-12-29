//! The page's commands for the project editor. The page names a project and where its box is;
//! the address, the token and the host's file paths stay in the shell.

#[cfg(target_os = "macos")]
use std::sync::Mutex;

use host_client::session::{Lost, Phase, Session, State as Link};
use serde_json::{Map, Value, json};
use tauri::{AppHandle, State};
use zeroize::Zeroizing;

/// The plugin the editor's host session is opened as.
const PLUGIN: &str = "ide-ui";
/// The longest refusal or state word the page is given.
const CODE_BYTES_MAX: usize = 64;
/// The longest project id.
const PROJECT_BYTES_MAX: usize = 128;
/// The fields of the host's state reply the page is given.
const SHOWN: [&str; 6] = ["state", "bytes", "total", "version", "code", "running"];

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

#[cfg(all(test, target_os = "macos"))]
mod tests;
