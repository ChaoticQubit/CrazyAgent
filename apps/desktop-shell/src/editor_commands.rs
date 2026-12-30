//! The page's commands for the project editor. The page names a project and where its box is;
//! the address, the token and the host's file paths stay in the shell.

use std::sync::Arc;
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, Ordering};

use host_client::session::{Lost, Phase, Session, State as Link};
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Manager, Runtime, State};
use zeroize::Zeroizing;

/// The plugin the editor's host session is opened as.
const PLUGIN: &str = "ide-ui";
/// The longest refusal or state word the page is given.
const CODE_BYTES_MAX: usize = 64;
/// The most open editors the page is told of, and the longest name of one.
const SEATS_MAX: usize = 16;
const NAME_CHARS_MAX: usize = 128;
/// The longest project id.
const PROJECT_BYTES_MAX: usize = 128;
/// The fields of the host's state reply the page is given.
const SHOWN: [&str; 6] = ["state", "bytes", "total", "version", "code", "running"];

/// Whether a text of the host is a plain code or state word, which may be handed on.
fn word(text: &str) -> bool {
    let allowed = |each| matches!(each, 'a'..='z' | '0'..='9' | '_');
    (1..=CODE_BYTES_MAX).contains(&text.len()) && text.chars().all(allowed)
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

/// The open editors as the page may have them.
///
/// # Errors
///
/// The host's refusal code, or `editor_reply_malformed` for a reply without a list.
fn seats(reply: &Value) -> Result<Value, String> {
    refusal(reply)?;
    let open = reply["open"].as_array().ok_or("editor_reply_malformed")?;
    let shown = |each: &Value| {
        let project = named(each["project"].as_str()?).ok()?;
        let name = each["name"].as_str()?.chars().filter(|one| {
            !one.is_control() && !matches!(one, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        });
        let name: String = name.take(NAME_CHARS_MAX).collect();
        Some(json!({ "project": project, "name": name }))
    };
    let open: Vec<Value> = open.iter().filter_map(shown).take(SEATS_MAX).collect();
    Ok(json!({ "open": open }))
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

/// What the page's editor commands share: a host session of their own, so that a question
/// about a start marks no other call's host silent, and the kept views.
pub struct Editor {
    host: Session,
    #[cfg(target_os = "macos")]
    keeper: keeper::Keeper<view::Shell>,
    asking: Arc<asking::Asking>,
    #[cfg(target_os = "macos")]
    held: ends::Held,
    #[cfg(target_os = "macos")]
    app: AppHandle,
}

impl Editor {
    /// The commands over a host session that nothing else uses.
    pub fn new(app: &AppHandle, host: Session) -> Self {
        #[cfg(not(target_os = "macos"))]
        let _ = app;
        Self {
            host,
            #[cfg(target_os = "macos")]
            keeper: keeper::Keeper::new(view::Shell(app.clone())),
            asking: Arc::default(),
            #[cfg(target_os = "macos")]
            held: ends::Held::default(),
            #[cfg(target_os = "macos")]
            app: app.clone(),
        }
    }

    /// Brings the app's main window forward, for an editor in a window of its own.
    #[cfg(target_os = "macos")]
    fn come_forward(&self) {
        if let Some(window) = self.app.get_window("main") {
            let _ = window.set_focus();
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

/// What the page is told when it says where an editor's box is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Placed {
    /// The editor ended by itself since the page was last told, so text that was not saved may
    /// be gone.
    lost: bool,
    /// The editor is in a window of its own, not over the box.
    apart: bool,
}

/// The one action the page asks of the host itself.
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Where the build stands.
    State,
    /// Downloads the build unless it is there.
    Fetch,
    /// Closes the project's editor, after asking when files may be unsaved.
    Close,
    /// Names the editors that are open.
    Seats,
    /// Whether the owner pressed the editor's button for the project's Changes page, and the
    /// push that waits for the owner's answer.
    Page,
    /// The owner's answer to the push of an id.
    Push { id: String, approve: bool },
    /// What the owner is shown of one saved command before the editor's terminal runs it.
    Plan { version: u64, line: u32 },
    /// Runs the planned command in a new terminal the open editor shows.
    Run {
        version: u64,
        line: u32,
        digest: String,
    },
    /// Shows a file of the project, or of one agent's copy, in the open editor.
    Reveal {
        agent: Option<String>,
        path: String,
        line: Option<u32>,
    },
}

/// Where the build stands, a fetch of it, the open editors, the end of the project's editor,
/// a saved command's plan and its run there, or a file shown there. Output: the host's reply without any address or
/// path but the folder a plan names; `running` stays true when the owner keeps it.
///
/// # Errors
///
/// A fixed `editor_*` code, or the code of the lost host.
#[tauri::command]
pub async fn editor_ask(
    editor: State<'_, Editor>,
    action: Action,
    project: String,
) -> Result<Value, String> {
    if !cfg!(target_os = "macos") {
        return Err("editor_platform_unqualified".to_owned());
    }
    let project = named(&project)?;
    if let Some((phase, body)) = wanted::request(&action, project)? {
        #[cfg(target_os = "macos")]
        if matches!(action, Action::Page) {
            return asked_page(&editor, project, phase, body).await;
        }
        let reply = editor.ask(phase, body).await;
        let told = wanted::answer(&action, &reply.map_err(|lost| lost.code().to_owned())?)?;
        return Ok(told);
    }
    let (phase, body) = match action {
        Action::State => (Phase::Render, json!({ "do": "state", "project": project })),
        Action::Fetch => (Phase::Act, json!({ "do": "fetch" })),
        Action::Seats => {
            let reply = editor.ask(Phase::Render, json!({ "do": "seats" })).await;
            return seats(&reply.map_err(|lost| lost.code().to_owned())?);
        }
        #[cfg(target_os = "macos")]
        Action::Close => return public(editor.close(project).await?),
        #[cfg(not(target_os = "macos"))]
        Action::Close => return Err("editor_platform_unqualified".to_owned()),
        Action::Page
        | Action::Push { .. }
        | Action::Plan { .. }
        | Action::Run { .. }
        | Action::Reveal { .. } => {
            return Err("editor_command_invalid".to_owned());
        }
    };
    let reply = editor.ask(phase, body).await;
    public(reply.map_err(|lost| lost.code().to_owned())?)
}

/// What the project's editor asks of the app: its Changes page, only while the owner is using
/// that editor, and an answer about a push, always. The app comes forward only for an editor
/// that is used. Output: the host's answer with `apart`, whether the editor has its own window.
///
/// # Errors
///
/// The host's refusal for an editor that is used, or a `*_malformed` code.
#[cfg(target_os = "macos")]
async fn asked_page(
    editor: &Editor,
    project: &str,
    phase: Phase,
    mut body: Value,
) -> Result<Value, String> {
    let (apart, used) = editor.keeper.used(project);
    body["used"] = used.into();
    let reply = editor.ask(phase, body).await;
    let reply = reply.map_err(|lost| lost.code().to_owned());
    let mut told = match reply.and_then(|reply| wanted::answer(&Action::Page, &reply)) {
        Err(_) if !used => json!({ "changes": false }),
        told => told?,
    };
    told["apart"] = apart.into();
    if used && (told["changes"] == true || told["push"]["fresh"] == true) {
        editor.come_forward();
    }
    Ok(told)
}

/// Opens a project's editor in a hidden view, or keeps the one already open for it.
///
/// # Errors
///
/// A fixed `editor_*` code, or the code of the lost host.
#[tauri::command]
pub async fn editor_open(editor: State<'_, Editor>, project: String) -> Result<(), String> {
    let project = named(&project)?;
    #[cfg(target_os = "macos")]
    return editor.open(project).await;
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (editor, project);
        Err("editor_platform_unqualified".to_owned())
    }
}

/// Puts the editor over its box, or hides it while something covers the box. For an editor in a
/// window of its own the box is noted, and the editor returns to it once that window closes.
/// Inputs: the project, the box in page pixels, the page's `innerHeight` and whether it is
/// covered.
///
/// # Errors
///
/// `editor_view_missing` when no editor of the project is open or the owner left its tab,
/// `editor_view_crashed`, `editor_rect_invalid` or `editor_view_failed`.
#[tauri::command]
pub async fn editor_place(
    editor: State<'_, Editor>,
    project: String,
    rect: [f64; 4],
    viewport: f64,
    covered: bool,
) -> Result<Placed, String> {
    #[cfg(target_os = "macos")]
    return Ok(editor.keeper.place(&project, rect, viewport, covered)?);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (editor, project, rect, viewport, covered);
        Err("editor_platform_unqualified".to_owned())
    }
}

/// Moves a project's open editor to a window of its own or brings that window forward, or puts
/// the editor back in its tab. It is not loaded again either way. Inputs: the project and
/// whether it is to be in its own window.
///
/// # Errors
///
/// `editor_view_missing` when no editor of the project is open, `editor_view_crashed`,
/// `editor_apart_failed` or `editor_apart_hidden`.
#[tauri::command]
pub async fn editor_window(
    editor: State<'_, Editor>,
    project: String,
    apart: bool,
) -> Result<(), String> {
    let project = named(&project)?;
    #[cfg(target_os = "macos")]
    {
        if apart {
            return editor.move_out(project).await;
        }
        editor.keeper.come_home(project);
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (editor, project, apart);
        Err("editor_platform_unqualified".to_owned())
    }
}

/// Hides the editor, kept loaded, because the owner left its tab.
///
/// # Errors
///
/// None.
#[tauri::command]
pub async fn editor_leave(editor: State<'_, Editor>) -> Result<(), String> {
    editor.leave();
    Ok(())
}

impl Editor {
    /// Notes a plugin's call the owner is asked about, when carrying it out would end a
    /// project's editor. Inputs: the capability, its input, the page's answer and the session
    /// that holds the call. Output: the answer as it was.
    pub fn asked(
        &self,
        capability: &str,
        input: &Value,
        answer: Value,
        session: &Session,
    ) -> Value {
        #[cfg(target_os = "macos")]
        self.held
            .note(capability, input, &answer, |ticket| session.awaits(ticket));
        #[cfg(not(target_os = "macos"))]
        let _ = (capability, input, session);
        answer
    }

    /// Carries the owner's answer to the call of a ticket on. An editor the call would end with
    /// files that may be unsaved is asked about first, in the app's own dialog, and the view of
    /// one it did end is taken out at once, with its own window. Inputs: the ticket, whether
    /// they approved and what gives the call its answer. Output: the page's answer,
    /// `owner_ask_gone` for a second yes while the first is still carried out.
    pub async fn settle<Settled>(
        &self,
        ticket: u64,
        approve: bool,
        settle: impl FnOnce(bool) -> Settled,
    ) -> Value
    where
        Settled: Future<Output = Value>,
    {
        #[cfg(target_os = "macos")]
        {
            let changes = AtomicBool::new(false);
            let may = |change, name| {
                changes.store(true, Ordering::Relaxed);
                async move { self.may_change(&change, name).await }
            };
            let answer = self.held.settle(ticket, approve, may, settle).await;
            if changes.into_inner() {
                let app = self.app.clone();
                tauri::async_runtime::spawn(async move { app.state::<Self>().look().await });
            }
            answer.unwrap_or_else(|| {
                let refused = json!({ "kind": "failed", "code": "owner_ask_gone" });
                json!({ "reply": { "refused": refused }, "uncertain": false })
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = ticket;
            settle(approve).await
        }
    }

    /// Hides the editor, kept loaded, and lets no late start show it.
    pub fn leave(&self) {
        #[cfg(target_os = "macos")]
        self.keeper.leave();
    }

    /// Whether no editor is loaded, so that the app may end with no question. It never waits.
    pub fn none_loaded(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.keeper.loaded().is_some_and(|each| each.is_empty());
        #[cfg(not(target_os = "macos"))]
        true
    }

    /// Whether every editor may close, asking the owner about unsaved files.
    fn may_all_end(&self) -> bool {
        if self.none_loaded() {
            return true;
        }
        self.asking.all(|| {
            #[cfg(target_os = "macos")]
            let may = self.may_all_close();
            #[cfg(not(target_os = "macos"))]
            let may = true;
            may
        })
    }
}

/// Runs `then` on a thread of its own with whether every editor may close, which the owner is
/// asked when one holds unsaved files or cannot say. Inputs: the app and what follows.
pub fn before_end<R: Runtime>(app: &AppHandle<R>, then: impl FnOnce(bool) + Send + 'static) {
    let app = app.clone();
    std::thread::spawn(move || {
        let may = app
            .try_state::<Editor>()
            .is_none_or(|editor| editor.may_all_end());
        then(may);
    });
}

/// Starts what runs beside the editors for as long as the app does: their servers are kept
/// from idling, and a quit asks about unsaved files. Call it on the main thread.
#[cfg(target_os = "macos")]
pub fn follow(app: &AppHandle) {
    let kept = app.clone();
    tauri::async_runtime::spawn(async move { kept.state::<Editor>().keep().await });
    let quitting = app.clone();
    let held = native_terminal::quit::hold(move || {
        let now = quitting.state::<Editor>().none_loaded();
        if !now {
            let app = quitting.clone();
            before_end(&quitting, move |may| {
                let _ = app.run_on_main_thread(move || native_terminal::quit::answer(may));
            });
        }
        now
    });
    if let Err(code) = held {
        eprintln!("{code}");
    }
}

/// Has the app menu follow the keys back to the main window. It never waits.
#[cfg(target_os = "macos")]
pub fn main_has_keys(app: &AppHandle) {
    if let Some(editor) = app.try_state::<Editor>() {
        editor.keeper.has_keys(None);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(editor) = app.try_state::<Editor>() {
            editor.keeper.keys_moved();
        }
    });
}

/// Keeps where the editors' own windows are, before the app ends. It never waits.
#[cfg(target_os = "macos")]
pub fn remember_windows(app: &AppHandle) {
    if let Some(editor) = app.try_state::<Editor>() {
        editor.keeper.remember();
    }
}

/// Notes that the web process of a view ended. Input: the view's label.
#[cfg(target_os = "macos")]
pub fn view_ended(app: &AppHandle, label: &str) {
    let (app, label) = (app.clone(), label.to_owned());
    tauri::async_runtime::spawn(async move {
        if let Some(editor) = app.try_state::<Editor>() {
            editor.keeper.ended(&label);
        }
    });
}

mod asking;
#[cfg(target_os = "macos")]
mod ends;
#[cfg(target_os = "macos")]
mod keeper;
#[cfg(target_os = "macos")]
mod view;
mod wanted;

#[cfg(all(test, target_os = "macos"))]
mod tests;
