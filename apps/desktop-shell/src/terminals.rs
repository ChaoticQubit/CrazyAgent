//! The owner's live terminals: each is opened through the host's `terminal` request and drawn
//! by the native renderer over the web view. Terminal bytes pass between the two here and
//! reach neither a plugin nor the page.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use kernel_processes::terminal::DESKTOP_VIEWS_MAX;
use native_terminal::host::{Ending, Fed, OUTPUT_BYTES_MAX, Wire};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use host_client::session::{Lost, Phase, Session, State};

/// The bundled plugin the terminal session says hello as. It holds no permission, and the
/// `terminal` request needs none.
pub const SESSION_PLUGIN: &str = "terminals-ui";
/// Where that session is held, apart from the page plugin's own, which the frame releases.
const SESSION_KEY: &str = "shell:terminals";

/// The code of a request that never reached the host, so asking it again starts nothing twice.
pub const UNSENT: &str = "terminal_request_unsent";
/// The host's code for an end after which something the terminal started may still run.
pub const UNCONFIRMED: &str = "agents_stop_unconfirmed";
/// The code of a request that may have reached the host and whose outcome is not known.
pub const UNANSWERED: &str = "terminal_reply_missing";

/// The longest an opening that goes on is followed. It is far above the slowest start seen,
/// 17 s with every program it runs delayed by 1.5 s, and it frees the view and the page of a
/// start whose program is stuck.
const OPENING_MAX: Duration = Duration::from_secs(300);
/// The rest between two asks for an opening; the host itself holds each ask open while it goes on.
const OPENING_GAP: Duration = Duration::from_millis(250);

/// The most typed bytes held for a host that was not reached, four requests' worth.
const HELD_BYTES_MAX: usize = 64 * 1024;
/// The longest typing waits for the host, which is as long as lost reads are borne. Keys sent
/// any later would reach a program the owner no longer looks at.
const HELD_FOR: Duration = LOST_WAIT.saturating_mul(LOST_READS_MAX);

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

/// The most terminals of agents the shell keeps at once, and the most shells. Each has room of its
/// own, so that an owner with many agents can always open a shell.
pub const TERMINALS_MAX: usize = 16;
pub const SHELLS_MAX: usize = 8;
const _: () = assert!(TERMINALS_MAX + SHELLS_MAX < DESKTOP_VIEWS_MAX);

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
    /// Whether it opens a shell, which no agent runs in.
    fn is_shell(&self) -> bool {
        matches!(self, Self::Shell { .. } | Self::Command { .. })
    }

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
    /// Whether it is a shell that is gone while its end could not be confirmed, so nothing of it is
    /// left to show and only a close takes it off.
    pub unended: bool,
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

    /// Whether what a target names finds no room: an agent's terminal among the agents', a shell
    /// among the shells. A terminal already kept always has its place.
    pub fn full(&self, target: &Target) -> bool {
        let held = self.held();
        if let Target::Agent { id, .. } | Target::Attach { id, .. } = target
            && held.contains_key(id)
        {
            return false;
        }
        let shell = target.is_shell();
        let kept = held.values().filter(|listed| listed.shell == shell).count();
        kept >= if shell { SHELLS_MAX } else { TERMINALS_MAX }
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
            shell: target.is_shell(),
            unended: false,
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

    /// Lists a shell again that was taken out and could not be confirmed ended, with no view.
    /// An agent's terminal is left out. Input: what was kept of it.
    pub fn put_back(&self, listed: Listed) {
        if listed.shell {
            let listed = Listed {
                view: None,
                unended: true,
                ..listed
            };
            self.held().insert(listed.terminal.clone(), listed);
        }
    }

    /// Keeps the shells the host still runs that this app does not hold, as after it was
    /// opened again, each under a title no held terminal has. Input: the host's reply to
    /// `shells`, which also says of each, held or not, whether it is gone with its end not confirmed.
    /// A row of the wrong shape is left out.
    pub fn restore(&self, reply: &Value) {
        let mut held = self.held();
        let mut rows: Vec<&Value> = reply["shells"].as_array().into_iter().flatten().collect();
        rows.sort_by_key(|row| row["terminal"].as_str().map(|id| (id.len(), id)));
        for row in rows {
            let named = |key: &str| row[key].as_str().filter(|text| plain(text, NAME_BYTES_MAX));
            let (Some(terminal), Some(project)) = (named("terminal"), named("project")) else {
                continue;
            };
            let unended = row["unended"] == true;
            if let Some(listed) = held.get_mut(terminal) {
                listed.unended = unended;
                continue;
            }
            let shells = held.values().filter(|listed| listed.shell).count();
            if shells >= SHELLS_MAX {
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
                unended,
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
/// read or a resize may be repeated after a loss. A host an earlier loss silenced is woken first.
async fn ask(session: &Session, phase: Phase, action: &Value) -> Result<Value, Lost> {
    if session.state() == State::HostSilent {
        session.wake().await;
    }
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

/// The code an opening's loss is told as.
fn lost_code(lost: Lost) -> String {
    match lost {
        Lost::NotSent(_) => UNSENT.to_owned(),
        Lost::NoFrame(_) => UNANSWERED.to_owned(),
        Lost::Refused(code) => code,
    }
}

/// Opens a terminal in the host, following an opening that goes on until it ended.
///
/// # Errors
///
/// The host's refusal code, [`UNSENT`] when the host never got the request, or
/// [`UNANSWERED`] when the terminal may have been started and nothing says so.
pub async fn open_host(session: &Session, action: &Value) -> Result<Opening, String> {
    open_within(session, action, OPENING_MAX).await
}

/// [`open_host`] with the longest an opening that goes on is followed.
async fn open_within(session: &Session, action: &Value, most: Duration) -> Result<Opening, String> {
    let mut reply = ask(session, Phase::Act, action).await.map_err(lost_code)?;
    if let Some(number) = reply.get("opening") {
        let number = number
            .as_str()
            .filter(|number| plain(number, NAME_BYTES_MAX))
            .ok_or_else(|| "host_reply_malformed".to_owned())?;
        reply = follow(session, number, most).await?;
    }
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

/// Asks for an opening until it ended. A loss on the way is asked again, as the ask is a
/// read. Inputs: the session, the opening's id and the longest to ask for. Output: the
/// host's last reply, or [`UNANSWERED`] past that time or for an opening the host lost.
async fn follow(session: &Session, number: &str, most: Duration) -> Result<Value, String> {
    let action = json!({ "do": "opening", "id": number });
    let end = tokio::time::Instant::now() + most;
    while tokio::time::Instant::now() < end {
        tokio::time::sleep(OPENING_GAP).await;
        match ask(session, Phase::Render, &action).await {
            Ok(reply) if reply.get("opening").is_some() => {}
            Ok(reply) => match reply["refused"].as_str() {
                Some("terminal_opening_unknown" | "terminal_opening_lost") => break,
                _ => return Ok(reply),
            },
            Err(Lost::Refused(code)) => return Err(code),
            Err(Lost::NotSent(_) | Lost::NoFrame(_)) => {}
        }
    }
    Err(UNANSWERED.to_owned())
}

/// Has the host take the view's size for a terminal that is already open, which shows that
/// it answers. A refusal is left to the reads that follow. Inputs: the session, the terminal
/// and the view's grid.
///
/// # Errors
///
/// [`UNSENT`] or [`UNANSWERED`] for a host that did not answer.
pub(crate) async fn reach_host(
    session: &Session,
    terminal: &str,
    rows: u16,
    cols: u16,
) -> Result<(), String> {
    let action = json!({ "do": "resize", "id": terminal, "rows": rows, "cols": cols });
    ask(session, Phase::Render, &action)
        .await
        .map(|_| ())
        .map_err(lost_code)
}

/// Ends what runs in a terminal. A terminal the host no longer knows is closed already.
///
/// # Errors
///
/// [`UNCONFIRMED`] when the host can't tell whether everything the terminal started has ended.
pub async fn close_host(session: &Session, terminal: &str) -> Result<(), &'static str> {
    let action = json!({ "do": "close", "id": terminal });
    let reply = ask(session, Phase::Act, &action).await;
    let unconfirmed = reply.is_ok_and(|reply| reply["refused"] == UNCONFIRMED);
    if unconfirmed {
        Err(UNCONFIRMED)
    } else {
        Ok(())
    }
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

/// Why typing stopped short.
enum Stopped {
    /// The request from this byte on never reached the host.
    Unsent(usize),
    Ended(Ending),
}

/// Types bytes, waiting while the program's input queue is full. A refused chunk was not
/// typed; a lost one may have been, so it is never sent again.
async fn type_bytes(
    session: &Session,
    terminal: &str,
    verb: &str,
    bytes: &[u8],
) -> Result<(), Stopped> {
    for (place, chunk) in bytes.chunks(INPUT_CHUNK_BYTES).enumerate() {
        let hex: String = chunk.iter().map(|byte| format!("{byte:02x}")).collect();
        let action = json!({ "do": verb, "id": terminal, "data_hex": hex });
        let mut tries = 0;
        loop {
            let reply = ask(session, Phase::Act, &action)
                .await
                .map_err(|lost| match lost {
                    Lost::NotSent(_) => Stopped::Unsent(place * INPUT_CHUNK_BYTES),
                    Lost::NoFrame(_) | Lost::Refused(_) => Stopped::Ended(Ending::Lost),
                })?;
            match refusal(&reply) {
                None => break,
                Some(code) if code == "exec_input_full" && tries < FULL_RETRIES => {
                    tries += 1;
                    tokio::time::sleep(FULL_WAIT).await;
                }
                Some(code) if code == "exec_run_ended" => return Ok(()),
                Some(code) => return Err(Stopped::Ended(Ending::Refused(code))),
            }
        }
    }
    Ok(())
}

/// Bytes on their way to the program, and the Enter that follows them when they are a paste.
struct Typed {
    verb: &'static str,
    bytes: Vec<u8>,
    enter: Option<Vec<u8>>,
}

/// What one view types, in the order it was asked. What never reached the host stays here
/// and is sent again.
#[derive(Default)]
struct Typing {
    held: VecDeque<Typed>,
    /// When what is held is sent again, none while nothing waits for the host.
    again: Option<tokio::time::Instant>,
    /// Since when the host has not been reached for what is held.
    since: Option<tokio::time::Instant>,
    /// The Enter of the last paste and when it is due.
    entering: Option<(tokio::time::Instant, Vec<u8>)>,
}

impl Typing {
    fn add(&mut self, verb: &'static str, bytes: Vec<u8>, enter: Option<Vec<u8>>) {
        self.held.push_back(Typed { verb, bytes, enter });
    }

    /// Queues the due Enter in front of everything that waited for it.
    fn enter(&mut self) {
        let (_, bytes) = self.entering.take().expect("a due Enter is held");
        self.held.push_front(Typed {
            verb: "input",
            bytes,
            enter: None,
        });
    }

    /// Sends what is held, up to a paste whose Enter has to wait, unless the host has to be
    /// waited for.
    ///
    /// # Errors
    ///
    /// The view's end, also for more than [`HELD_BYTES_MAX`] waiting for the host or for
    /// waiting past [`HELD_FOR`].
    async fn send(&mut self, session: &Session, terminal: &str) -> Result<(), Ending> {
        while self.again.is_none() && self.entering.is_none() {
            let Some(next) = self.held.front_mut() else {
                break;
            };
            match type_bytes(session, terminal, next.verb, &next.bytes).await {
                Ok(()) => {
                    self.since = None;
                    if let Some(enter) = self.held.pop_front().and_then(|typed| typed.enter) {
                        self.entering = Some((tokio::time::Instant::now() + ENTER_REST, enter));
                    }
                }
                Err(Stopped::Unsent(from)) => {
                    next.bytes.drain(..from);
                    self.since.get_or_insert_with(tokio::time::Instant::now);
                    self.again = Some(tokio::time::Instant::now() + LOST_WAIT);
                }
                Err(Stopped::Ended(ending)) => return Err(ending),
            }
        }
        let held: usize = self.held.iter().map(|typed| typed.bytes.len()).sum();
        let late = self.since.is_some_and(|since| since.elapsed() >= HELD_FOR);
        if self.again.is_some() && (late || held > HELD_BYTES_MAX) {
            return Err(Ending::Lost);
        }
        Ok(())
    }
}

/// Moves one view's terminal both ways until the view is gone: what its wire asks goes to the
/// host, and the host's output goes to `tell`. `replayed` says the terminal was open before,
/// so queries in what it already printed are not answered again. A program that ended or a
/// host that was lost is told once, and nothing is read after it. Typing that never reached
/// the host is held and sent again in order, also after the view closed. A message's Enter
/// follows its paste after [`ENTER_REST`]: until then what the wire asks next waits, output is
/// still read, and a view that closes still has the Enter typed. While `tell` waits for the
/// view no output is read, and what the wire asks still goes to the host.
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
    let mut typing = Typing::default();
    let mut closed = false;
    let mut telling: Option<Pin<Box<T>>> = None;
    loop {
        if closed && typing.held.is_empty() && typing.entering.is_none() {
            return;
        }
        let due = typing.entering.as_ref().map(|(at, _)| *at);
        let again = typing.again;
        let step = tokio::select! {
            biased;
            () = tokio::time::sleep_until(due.unwrap_or_else(tokio::time::Instant::now)), if due.is_some() => {
                typing.enter();
                busy = Instant::now();
                gap = Duration::from_millis(1);
                typing.send(session, terminal).await
            }
            () = tokio::time::sleep_until(again.unwrap_or_else(tokio::time::Instant::now)), if again.is_some() => {
                typing.again = None;
                typing.send(session, terminal).await
            }
            asked = wire.recv(), if due.is_none() && !closed => match asked {
                None => {
                    closed = true;
                    Ok(())
                }
                Some(Wire::Input(bytes)) if !over => {
                    busy = Instant::now();
                    gap = Duration::from_millis(1);
                    typing.add("input", bytes, None);
                    typing.send(session, terminal).await
                }
                Some(Wire::Message { paste, enter }) if !over => {
                    busy = Instant::now();
                    gap = Duration::from_millis(1);
                    typing.add("input", paste, Some(enter));
                    typing.send(session, terminal).await
                }
                Some(Wire::Reply(bytes)) if !over => {
                    busy = Instant::now();
                    gap = Duration::from_millis(1);
                    typing.add("reply", bytes, None);
                    typing.send(session, terminal).await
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
            typing = Typing::default();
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
