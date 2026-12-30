//! The owner's live terminals: each is opened through the host's `terminal` request and drawn
//! by the native renderer over the web view. Terminal bytes pass between the two here and
//! reach neither a plugin nor the page.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use native_terminal::host::{Ending, Fed, OUTPUT_BYTES_MAX, Wire};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use host_client::session::{Lost, Phase, Session};

/// The bundled plugin the terminal session says hello as. It holds no permission, and the
/// `terminal` request needs none.
pub const SESSION_PLUGIN: &str = "terminals-ui";
/// Where that session is held, apart from the page plugin's own, which the frame releases.
const SESSION_KEY: &str = "shell:terminals";

/// The most typed bytes one request carries; hex doubles them inside one request frame.
const INPUT_CHUNK_BYTES: usize = 16 * 1024;

/// How long output is waited for between two reads while a terminal is busy. The host never
/// holds a read open, so this gap is part of the time from a key to the screen.
const BUSY_GAP: Duration = Duration::from_millis(4);

/// The longest gap between two reads of a quiet terminal.
/// A read may be repeated, so one lost this many times in a row ends the view.
const LOST_READS_MAX: u32 = 20;
const LOST_WAIT: Duration = Duration::from_millis(250);
const QUIET_GAP: Duration = Duration::from_millis(100);

/// How long after the last typing or output a terminal counts as busy.
const BUSY_FOR: Duration = Duration::from_millis(500);

/// The most bytes of the action that carries a message, which with its session fits one frame.
const MESSAGE_ACTION_BYTES_MAX: usize = 60 * 1024;

/// How often and how long typing waits for a program that is not reading.
const FULL_RETRIES: u32 = 500;
const FULL_WAIT: Duration = Duration::from_millis(10);

/// The rest between a message's paste and its Enter, so a program does not read the Enter as
/// part of the paste. It is the rest CrazyAgent 2.4.4 gave.
const ENTER_REST: Duration = Duration::from_millis(200);

/// The most bytes of an id, a project or a harness name, and of a terminal's title.
const NAME_BYTES_MAX: usize = 128;
const TITLE_BYTES_MAX: usize = 256;

/// The most terminals the shell keeps at once.
pub const TERMINALS_MAX: usize = 16;

/// What the page asks to see in a terminal.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Target {
    /// A harness session in the worktree of an agent that is not running. The project is
    /// kept with the listed terminal and not sent to the host.
    Agent {
        id: String,
        #[serde(default)]
        project: Option<String>,
    },
    /// The one session a project keeps, on the harness named when one is.
    Project {
        project: String,
        #[serde(default)]
        harness: Option<String>,
    },
    /// The terminal of an agent of a project that already runs on one.
    Attach { id: String, project: String },
    /// A new agent of a harness in a project, as an interactive session.
    Session { project: String, harness: String },
    /// A login shell confined to a project.
    Shell { project: String },
    /// A new shell of a project with one command of its Install and use tab typed into it.
    /// The command is named by the list's version, its place there and the digest of the
    /// plan the owner confirmed; no text of it comes from the page.
    Command {
        project: String,
        version: u64,
        line: u32,
        digest: String,
    },
    /// A terminal that is already open, seen again.
    Open { terminal: String },
}

/// Whether a text the page sent is a plain name: 1 to `most` bytes with no control character.
fn plain(text: &str, most: usize) -> bool {
    !text.is_empty() && text.len() <= most && !text.chars().any(char::is_control)
}

/// Whether a text is a SHA-256 digest in lowercase hex.
pub(crate) fn is_digest(text: &str) -> bool {
    let lower_hex = |byte: u8| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase();
    text.len() == 64 && text.bytes().all(lower_hex)
}

impl Target {
    /// The host's opening action for a grid, none for a terminal that is already open.
    ///
    /// # Errors
    ///
    /// `terminal_target_invalid` for a name that is not plain.
    pub fn action(&self, rows: u16, cols: u16) -> Result<Option<Value>, &'static str> {
        let checked = |text: &str| plain(text, NAME_BYTES_MAX);
        let (valid, action) = match self {
            Self::Project { project, harness } => {
                let mut action =
                    json!({ "do": "project", "project": project, "rows": rows, "cols": cols });
                if let Some(harness) = harness {
                    action["harness"] = json!(harness);
                }
                (
                    checked(project) && harness.as_deref().is_none_or(checked),
                    Some(action),
                )
            }
            Self::Attach { id, project } => (
                checked(id) && checked(project),
                Some(json!({
                    "do": "attach", "id": id, "project": project, "rows": rows, "cols": cols,
                })),
            ),
            Self::Agent { id, project } => (
                checked(id) && project.as_deref().is_none_or(checked),
                Some(json!({ "do": "agent", "id": id, "rows": rows, "cols": cols })),
            ),
            Self::Session { project, harness } => (
                checked(project) && checked(harness),
                Some(json!({
                    "do": "session", "project": project, "harness": harness,
                    "rows": rows, "cols": cols,
                })),
            ),
            Self::Shell { project } => (
                checked(project),
                Some(json!({ "do": "shell", "project": project, "rows": rows, "cols": cols })),
            ),
            Self::Command {
                project,
                version,
                line,
                digest,
            } => (
                checked(project) && is_digest(digest),
                Some(json!({
                    "do": "command", "project": project, "version": version, "line": line,
                    "digest": digest, "rows": rows, "cols": cols,
                })),
            ),
            Self::Open { terminal } => (checked(terminal), None),
        };
        if valid {
            Ok(action)
        } else {
            Err("terminal_target_invalid")
        }
    }
}

impl Target {
    /// The project a terminal opened for this target belongs to, when the target names one.
    pub fn project(&self) -> Option<&str> {
        match self {
            Self::Project { project, .. }
            | Self::Attach { project, .. }
            | Self::Session { project, .. }
            | Self::Shell { project }
            | Self::Command { project, .. } => Some(project),
            Self::Agent { project, .. } => project.as_deref(),
            Self::Open { .. } => None,
        }
    }
}

/// A title as it is kept and said: control characters removed, cut to its bound.
pub fn title_of(text: &str) -> String {
    let mut title = String::new();
    for character in text.chars().filter(|c| !c.is_control()) {
        if title.len() + character.len_utf8() > TITLE_BYTES_MAX {
            break;
        }
        title.push(character);
    }
    if title.is_empty() {
        title.push_str("Terminal");
    }
    title
}

/// One open terminal of the shell: its host id, its title and the view that shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub terminal: String,
    pub title: String,
    pub view: Option<u64>,
    /// The project it was opened for, when the opening named one.
    pub project: Option<String>,
    /// Whether it is a shell, which the Terminals tab shows again.
    pub shell: bool,
}

/// The terminals the shell opened, in the order of their host ids. The host lists none, so
/// this is what the page switches between.
#[derive(Default)]
pub struct Terminals {
    open: Mutex<BTreeMap<String, Listed>>,
}

impl Terminals {
    fn held(&self) -> MutexGuard<'_, BTreeMap<String, Listed>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether one more terminal may be opened.
    pub fn full(&self) -> bool {
        self.held().len() >= TERMINALS_MAX
    }

    /// Keeps a terminal the host opened. One already kept keeps the view that shows it,
    /// which [`Self::shown`] then hands back to be closed.
    pub fn keep(&self, terminal: &str, title: String, target: &Target) {
        let mut held = self.held();
        let view = held.get(terminal).and_then(|listed| listed.view);
        let listed = Listed {
            terminal: terminal.to_owned(),
            title,
            view,
            project: target.project().map(str::to_owned),
            shell: matches!(target, Target::Shell { .. } | Target::Command { .. }),
        };
        held.insert(terminal.to_owned(), listed);
    }

    /// Records the view that shows a terminal. Output: the view it had, or
    /// `terminal_unknown` for a terminal the shell did not open.
    ///
    /// # Errors
    ///
    /// `terminal_unknown`.
    pub fn shown(&self, terminal: &str, view: u64) -> Result<Option<u64>, &'static str> {
        let mut held = self.held();
        let listed = held.get_mut(terminal).ok_or("terminal_unknown")?;
        Ok(listed.view.replace(view))
    }

    /// The terminal a view shows and whether it is a shell.
    pub fn behind(&self, view: u64) -> Option<(String, bool)> {
        self.held()
            .values()
            .find(|listed| listed.view == Some(view))
            .map(|listed| (listed.terminal.clone(), listed.shell))
    }

    /// Forgets that a view shows its terminal, which stays open.
    pub fn view_gone(&self, view: u64) {
        for listed in self.held().values_mut() {
            if listed.view == Some(view) {
                listed.view = None;
            }
        }
    }

    /// Takes a terminal out. Output: what was kept of it.
    pub fn take(&self, terminal: &str) -> Option<Listed> {
        self.held().remove(terminal)
    }

    /// Keeps the shells the host still runs that this app does not hold, as after it was
    /// opened again, each under a title no held terminal has. Input: the host's reply to
    /// `shells`. A row of the wrong shape is left out.
    pub fn restore(&self, reply: &Value) {
        let mut held = self.held();
        let mut rows: Vec<&Value> = reply["shells"].as_array().into_iter().flatten().collect();
        rows.sort_by_key(|row| row["terminal"].as_str().map(|id| (id.len(), id)));
        for row in rows {
            let named = |key: &str| row[key].as_str().filter(|text| plain(text, NAME_BYTES_MAX));
            let (Some(terminal), Some(project)) = (named("terminal"), named("project")) else {
                continue;
            };
            if held.contains_key(terminal) || held.len() >= TERMINALS_MAX {
                continue;
            }
            let title = (1..)
                .map(|number| match number {
                    1 => "Shell".to_owned(),
                    _ => format!("Shell {number}"),
                })
                .find(|title| held.values().all(|listed| listed.title != *title))
                .expect("a free number");
            let listed = Listed {
                terminal: terminal.to_owned(),
                title,
                view: None,
                project: Some(project.to_owned()),
                shell: true,
            };
            held.insert(terminal.to_owned(), listed);
        }
    }

    /// Every open terminal.
    pub fn list(&self) -> Vec<Listed> {
        self.held().values().cloned().collect()
    }
}

/// Sends one terminal action. An action that types, opens or ends goes out exactly once; a
/// read or a resize may be repeated after a loss.
async fn ask(session: &Session, phase: Phase, action: &Value) -> Result<Value, Lost> {
    let action = Zeroizing::new(action.to_string());
    session
        .on_session_apart(SESSION_KEY, SESSION_PLUGIN, phase, |id| {
            Zeroizing::new(format!(
                r#"{{"op":"terminal","session":"{id}","action":{}}}"#,
                action.as_str()
            ))
        })
        .await
}

/// The host's fixed refusal code in a reply, cut to the shape a code has.
fn refusal(reply: &Value) -> Option<String> {
    let code = reply.get("refused")?;
    let shaped = code.as_str().filter(|code| {
        plain(code, NAME_BYTES_MAX)
            && code
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
    });
    Some(shaped.unwrap_or("host_reply_malformed").to_owned())
}

/// What the owner is shown of one command before it runs, and the digest that confirms it.
#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Plan {
    pub line: String,
    pub folder: String,
    pub access: String,
    pub network: String,
    pub mode: String,
    pub digest: String,
}

/// The most bytes of a command's line and of a project folder's path.
const LINE_BYTES_MAX: usize = 512;
const FOLDER_BYTES_MAX: usize = 4096;

/// The plan in a reply of the host, taken only when the sheet can say all of it.
///
/// # Errors
///
/// The host's refusal code, or `host_reply_malformed` for a line that is not 1 to 512
/// printable ASCII bytes, an empty or too long folder, an unknown access level, network or
/// mode, or a digest that is not one.
pub fn plan_of(reply: &Value) -> Result<Plan, String> {
    planned(reply, &["sandboxed", "full"])
}

/// [`plan_of`] for the editor's terminal, which also runs at the `own_branch` level.
///
/// # Errors
///
/// As [`plan_of`].
pub fn editor_plan_of(reply: &Value) -> Result<Plan, String> {
    planned(reply, &["sandboxed", "own_branch", "full"])
}

fn planned(reply: &Value, levels: &[&str]) -> Result<Plan, String> {
    if let Some(code) = refusal(reply) {
        return Err(code);
    }
    let malformed = || "host_reply_malformed".to_owned();
    let plan = Plan::deserialize(&reply["plan"]).map_err(|_| malformed())?;
    let line = (1..=LINE_BYTES_MAX).contains(&plan.line.len())
        && plan.line.bytes().all(|byte| (b' '..=b'~').contains(&byte));
    let said = levels.contains(&plan.access.as_str())
        && matches!(plan.network.as_str(), "open" | "https" | "none")
        && matches!(plan.mode.as_str(), "type_and_run" | "type_only");
    let folder = (1..=FOLDER_BYTES_MAX).contains(&plan.folder.len());
    if line && said && folder && is_digest(&plan.digest) {
        Ok(plan)
    } else {
        Err(malformed())
    }
}

/// Asks the host for its plan of one command of a project.
///
/// # Errors
///
/// As [`plan_of`], or the reason the host could not be asked.
pub async fn plan_host(
    session: &Session,
    project: &str,
    version: u64,
    line: u32,
) -> Result<Plan, String> {
    if !plain(project, NAME_BYTES_MAX) {
        return Err("terminal_target_invalid".to_owned());
    }
    let action =
        json!({ "do": "command_plan", "project": project, "version": version, "line": line });
    let reply = ask(session, Phase::Act, &action)
        .await
        .map_err(|lost| lost.code().to_owned())?;
    plan_of(&reply)
}

/// What the host's opening answered: the terminal's id, and whether its program already
/// ran, so what it has printed is shown again and not answered again.
#[derive(Debug, PartialEq, Eq)]
pub struct Opening {
    pub terminal: String,
    pub running: bool,
}

/// Opens a terminal in the host.
///
/// # Errors
///
/// The host's refusal code, or the reason it could not be asked.
pub async fn open_host(session: &Session, action: &Value) -> Result<Opening, String> {
    let reply = ask(session, Phase::Act, action)
        .await
        .map_err(|lost| lost.code().to_owned())?;
    if let Some(code) = refusal(&reply) {
        return Err(code);
    }
    reply["terminal"]
        .as_str()
        .filter(|id| plain(id, NAME_BYTES_MAX))
        .map(|terminal| Opening {
            terminal: terminal.to_owned(),
            running: reply["running"] == true,
        })
        .ok_or_else(|| "host_reply_malformed".to_owned())
}

/// Ends what runs in a terminal. A terminal the host no longer knows is closed already.
pub async fn close_host(session: &Session, terminal: &str) {
    let _ = ask(
        session,
        Phase::Act,
        &json!({ "do": "close", "id": terminal }),
    )
    .await;
}

/// Lists again the shells the host still runs. A host that cannot say adds none.
pub async fn restore_host(session: &Session, terminals: &Terminals) {
    match ask(session, Phase::Render, &json!({ "do": "shells" })).await {
        Ok(reply) => terminals.restore(&reply),
        Err(lost) => eprintln!("terminal_shells_unread code={}", lost.code()),
    }
}

/// The bytes of a hex text of at most `OUTPUT_BYTES_MAX` bytes.
fn bytes_of(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) || hex.len() > 2 * OUTPUT_BYTES_MAX || !hex.is_ascii() {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok())
        .collect()
}

/// One read of a terminal's output.
struct Output {
    data: Vec<u8>,
    next: u64,
    dropped: u64,
    ended: bool,
    exit_code: Option<i32>,
}

async fn read(session: &Session, terminal: &str, from: u64) -> Result<Output, Ending> {
    let action = json!({ "do": "read", "id": terminal, "from": from });
    let reply = ask(session, Phase::Render, &action)
        .await
        .map_err(|_| Ending::Lost)?;
    if let Some(code) = refusal(&reply) {
        return Err(Ending::Refused(code));
    }
    let output = &reply["output"];
    let parsed = (|| {
        Some(Output {
            data: bytes_of(output["data_hex"].as_str()?)?,
            next: output["next"].as_u64().filter(|next| *next >= from)?,
            dropped: output["dropped"].as_u64()?,
            ended: output["ended"].as_bool()?,
            exit_code: output["exit_code"]
                .as_i64()
                .and_then(|code| i32::try_from(code).ok()),
        })
    })();
    parsed.ok_or_else(|| Ending::Refused("host_reply_malformed".to_owned()))
}

/// Has the host type a message into an agent's terminal and press Enter, which it does only
/// where no question of the agent's can be hidden. Inputs: the session, the terminal and the
/// text. Returns once the message went in.
///
/// # Errors
///
/// `terminal_message_invalid` for more than one request carries,
/// `agents_message_unconfirmed` when the answer was lost, else the host's code.
pub(crate) async fn message_host(
    session: &Session,
    terminal: &str,
    text: &str,
) -> Result<(), String> {
    let action = json!({ "do": "message", "id": terminal, "text": text });
    if action.to_string().len() > MESSAGE_ACTION_BYTES_MAX {
        return Err("terminal_message_invalid".to_owned());
    }
    let reply = ask(session, Phase::Act, &action)
        .await
        .map_err(|lost| match lost {
            Lost::NotSent(code) => code.to_owned(),
            _ => "agents_message_unconfirmed".to_owned(),
        })?;
    refusal(&reply).map_or(Ok(()), Err)
}

/// Types bytes, waiting while the program's input queue is full. A refused chunk was not
/// typed; a lost one may have been, so it is never sent again.
async fn type_bytes(
    session: &Session,
    terminal: &str,
    verb: &str,
    bytes: &[u8],
) -> Result<(), Ending> {
    for chunk in bytes.chunks(INPUT_CHUNK_BYTES) {
        let hex: String = chunk.iter().map(|byte| format!("{byte:02x}")).collect();
        let action = json!({ "do": verb, "id": terminal, "data_hex": hex });
        let mut tries = 0;
        loop {
            let reply = ask(session, Phase::Act, &action)
                .await
                .map_err(|_| Ending::Lost)?;
            match refusal(&reply) {
                None => break,
                Some(code) if code == "exec_input_full" && tries < FULL_RETRIES => {
                    tries += 1;
                    tokio::time::sleep(FULL_WAIT).await;
                }
                Some(code) if code == "exec_run_ended" => return Ok(()),
                Some(code) => return Err(Ending::Refused(code)),
            }
        }
    }
    Ok(())
}

/// Moves one view's terminal both ways until the view is gone: what its wire asks goes to the
/// host, and the host's output goes to `tell`. `replayed` says the terminal was open before,
/// so queries in what it already printed are not answered again. A program that ended or a
/// host that was lost is told once, and nothing is read after it. A message's Enter follows
/// its paste after [`ENTER_REST`]: until then what the wire asks next waits, output is still
/// read, and a view that closes still has the Enter typed. While `tell` waits for the view no
/// output is read, and what the wire asks still goes to the host.
pub async fn pump<F, T>(
    session: &Session,
    terminal: &str,
    view: u64,
    replayed: bool,
    mut wire: mpsc::Receiver<Wire>,
    mut tell: F,
) where
    F: FnMut(Fed) -> T,
    T: Future<Output = ()>,
{
    let mut from = 0;
    let mut quiet = replayed;
    let mut gap = Duration::ZERO;
    let mut busy = Instant::now();
    let mut over = false;
    let mut lost = 0;
    let mut entering: Option<(tokio::time::Instant, Vec<u8>)> = None;
    let mut telling: Option<Pin<Box<T>>> = None;
    loop {
        let due = entering.as_ref().map(|(at, _)| *at);
        let step = tokio::select! {
            biased;
            () = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)), if due.is_some() => {
                let (_, enter) = entering.take().expect("a due Enter is held");
                busy = Instant::now();
                gap = Duration::from_millis(1);
                type_bytes(session, terminal, "input", &enter).await
            }
            asked = wire.recv(), if entering.is_none() => match asked {
                None => return,
                Some(Wire::Input(bytes)) if !over => {
                    busy = Instant::now();
                    gap = Duration::from_millis(1);
                    type_bytes(session, terminal, "input", &bytes).await
                }
                Some(Wire::Message { paste, enter }) if !over => {
                    busy = Instant::now();
                    gap = Duration::from_millis(1);
                    let pasted = type_bytes(session, terminal, "input", &paste).await;
                    if pasted.is_ok() {
                        entering = Some((tokio::time::Instant::now() + ENTER_REST, enter));
                    }
                    pasted
                }
                Some(Wire::Reply(bytes)) if !over => {
                    busy = Instant::now();
                    gap = Duration::from_millis(1);
                    type_bytes(session, terminal, "reply", &bytes).await
                }
                Some(Wire::Resize { cols, rows }) if !over => {
                    let action =
                        json!({ "do": "resize", "id": terminal, "rows": rows, "cols": cols });
                    ask(session, Phase::Render, &action)
                        .await
                        .map(|_| ())
                        .map_err(|_| Ending::Lost)
                }
                Some(_) => Ok(()),
            },
            () = async { telling.as_mut().expect("a view is told").await }, if telling.is_some() => {
                telling = None;
                Ok(())
            }
            () = tokio::time::sleep(gap), if !over && telling.is_none() => match read(session, terminal, from).await {
                Err(Ending::Lost) if lost < LOST_READS_MAX => {
                    lost += 1;
                    gap = LOST_WAIT;
                    Ok(())
                }
                Ok(output) => {
                    lost = 0;
                    let said = !output.data.is_empty() || output.dropped > 0;
                    let full = output.data.len() == OUTPUT_BYTES_MAX;
                    from = output.next;
                    if said {
                        busy = Instant::now();
                        let fed = Fed::Output {
                            view,
                            bytes: output.data,
                            dropped: output.dropped,
                            quiet,
                        };
                        telling = Some(Box::pin(tell(fed)));
                    }
                    quiet &= full;
                    gap = match () {
                        () if full => Duration::ZERO,
                        () if said || busy.elapsed() < BUSY_FOR => BUSY_GAP,
                        () => (gap.max(BUSY_GAP) * 2).min(QUIET_GAP),
                    };
                    match output.ended {
                        true => Err(Ending::Exited(output.exit_code)),
                        false => Ok(()),
                    }
                }
                Err(ending) => Err(ending),
            },
        };
        if let Err(ending) = step {
            over = true;
            entering = None;
            if let Some(told) = telling.take() {
                told.await;
            }
            tell(Fed::Ended { view, ending }).await;
        }
    }
}

#[cfg(all(test, unix))]
#[path = "terminals_tests.rs"]
mod tests;
