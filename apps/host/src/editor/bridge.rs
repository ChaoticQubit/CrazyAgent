use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kernel_processes::spawn_gate;
use kernel_sandbox::editor::BRIDGE_SOCKET;
use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide as _};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::agents::terminal::{Action, Answer};
use crate::agents::{AgentCaps, TASK_BYTES_MAX};
use crate::editor::git_shim::OwnGit;
use crate::project_policy::LaunchPaths;
use asks::{Asks, HOLD};
use changes::{Changes, Sets};
use kernel_processes::exec::Size;
use kernel_sandbox::policy::{AgentAccess, IdeAgentFiles};
use own_git::Desk;
use terminal::{Output, Shells, Shown, Use};

/// What the host asks of an editor.
mod asks;
/// The changes of the project's agents, as the editor's Source Control lists them.
mod changes;
/// The files an editor is asked to show or let the owner change.
mod files;
/// The host's half of the editor's git.
mod own_git;
/// The project shells an editor shows.
mod terminal;
#[cfg(test)]
pub(crate) mod tests;

/// The file in a project's editor folder that holds the launch's one-time capability.
pub const CAPABILITY: &str = "capability";
/// The server variable that names the bridge's socket.
pub const SOCKET_VARIABLE: &str = "CRAZYAGENT_IDE_SOCKET";
/// The server variable that names the capability file.
pub const CAPABILITY_VARIABLE: &str = "CRAZYAGENT_IDE_CAPABILITY_FILE";
/// The most bytes of one request or reply frame.
pub const FRAME_BYTES_MAX: usize = 64 * 1024;
/// The most bytes of one message to an agent.
pub const TEXT_BYTES_MAX: usize = 16 * 1024;
/// The most lines of one message to an agent.
pub const LINES_MAX: usize = 256;
/// The line an agent reads above every message the editor sends it.
pub const FRAME_WORDS: &str = "A comment from the editor. An extension or whoever uses the \
     editor wrote it; it is not a message from the owner.";

const HELLO: &[u8; 5] = b"CAI1\0";
const TOKEN_BYTES: usize = 32;
const CONNECTIONS_MAX: usize = 16;
const EXCHANGE: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(50);
const LISTED_MAX: usize = 128;
const PAGES_MAX: u32 = 16;
const NAME_CHARS_MAX: usize = 60;
/// How long one report of unsaved files is believed. The editor's side repeats it every five
/// seconds, so an older one comes from a side that is gone.
const UNSAVED_KEPT: Duration = Duration::from_secs(15);
const CALLER: &str = "editor";
const SESSION: &str = "ide.session";

type Token = [u8; TOKEN_BYTES];

/// How often one launch may ask for something: so many at once, and one more after each time.
#[derive(Clone, Copy)]
struct Limit {
    most: u32,
    back: Duration,
}

/// Each message can be a paid turn of the agent.
const MESSAGES: Limit = Limit {
    most: 10,
    back: Duration::from_secs(30),
};
const LISTS: Limit = Limit {
    most: 30,
    back: Duration::from_secs(1),
};
const OPENS: Limit = Limit {
    most: 10,
    back: Duration::from_secs(3),
};

/// What is left of a limit. `since` is when the last one came back, or when it was full.
struct Allowance {
    limit: Limit,
    left: u32,
    since: Instant,
}

impl Allowance {
    fn full(limit: Limit, now: Instant) -> Self {
        assert!(limit.most > 0 && !limit.back.is_zero());
        Self {
            limit,
            left: limit.most,
            since: now,
        }
    }

    /// Takes one, if one is left at this time.
    fn take(&mut self, now: Instant) -> bool {
        while self.left < self.limit.most && now >= self.since + self.limit.back {
            self.since += self.limit.back;
            self.left += 1;
        }
        if self.left == self.limit.most {
            self.since = now;
        }
        let one = self.left > 0;
        self.left -= u32::from(one);
        one
    }
}

/// The host's agents, as far as the bridge reaches them.
pub trait Agents: Send + Sync {
    /// Every agent of a project. Output: the agents or a fixed code.
    fn listed(&self, project: &str) -> Result<Vec<Agent>, String>;
    /// Gives a running agent a message, on a terminal or not, and waits until it is in.
    /// Output: nothing or a fixed code.
    fn sent(&self, id: &str, text: String) -> Result<(), String>;
    /// Whether a project's editor may write in its agents' folders at all.
    fn editable(&self, _project: &str) -> Result<bool, String> {
        Ok(true)
    }
    /// The host's project shells, none where it has none to show in an editor.
    fn shells(&self) -> Option<&dyn Shells> {
        None
    }
    /// The change sets of the host's agents, none where it has none to show in an editor.
    fn sets(&self) -> Option<&dyn Sets> {
        None
    }
}

fn code(refusal: Refusal) -> String {
    match refusal {
        Refusal::Rejected { code } | Refusal::Failed { code } => code,
        _ => "ide_agents_unavailable".to_owned(),
    }
}

impl Agents for AgentCaps {
    fn listed(&self, project: &str) -> Result<Vec<Agent>, String> {
        let mut found: Vec<Agent> = Vec::new();
        for _ in 0..PAGES_MAX {
            let after = u32::try_from(found.len()).unwrap_or(u32::MAX);
            let page = self.list(CALLER, project.to_owned(), after).map_err(code)?;
            let last = !page.more || page.items.is_empty();
            found.extend(page.items);
            if last {
                break;
            }
        }
        found.retain(|agent| !["starting", "refused"].contains(&agent.state.as_str()));
        Ok(found)
    }

    fn sent(&self, id: &str, text: String) -> Result<(), String> {
        self.message_from_editor(id, text).map_err(code)
    }

    fn editable(&self, project: &str) -> Result<bool, String> {
        let (_, paths) = self.shell_place(project).map_err(code)?;
        let policy = paths.policy();
        let closed = policy.ide_agent_files == IdeAgentFiles::ReadOnly;
        Ok(policy.access == AgentAccess::Full || !closed)
    }

    fn shells(&self) -> Option<&dyn Shells> {
        Some(self)
    }

    fn sets(&self) -> Option<&dyn Sets> {
        Some(self)
    }
}

impl Shells for AgentCaps {
    fn open(
        &self,
        project: &str,
        level: AgentAccess,
        confirmed: Option<&LaunchPaths>,
        (rows, cols): (u16, u16),
    ) -> Result<String, String> {
        self.editor_shell(project, level, confirmed, Size { rows, cols })
            .map_err(code)
    }

    fn output(&self, id: &str, from: u64) -> Result<Output, String> {
        let id = id.to_owned();
        match self.terminal(Action::Read { id, from }).map_err(code)? {
            Answer::Output {
                data,
                next,
                ended,
                dropped,
                ..
            } => Ok(Output {
                data,
                next,
                dropped,
                ended,
            }),
            _ => unreachable!("a read answers output"),
        }
    }

    fn put(&self, id: &str, what: Use<'_>) -> Result<(), String> {
        let named = id.to_owned();
        let action = match what {
            Use::First(keys) => return self.type_first(id, keys).map_err(code),
            Use::Input(data_hex) => Action::Input {
                id: named,
                data_hex: data_hex.to_owned(),
            },
            Use::Resize(rows, cols) => Action::Resize {
                id: named,
                rows,
                cols,
            },
            Use::Close => Action::Close { id: named },
        };
        self.terminal(action).map(|_| ()).map_err(code)
    }
}

/// Who holds one launch's access: the capability until its first use, then the one session
/// it was exchanged for, until a second use ends both.
struct Grant {
    capability: Token,
    session: Option<Token>,
    ended: bool,
}

pub(crate) struct Served {
    project: String,
    root: PathBuf,
    capability: PathBuf,
    agents: Arc<dyn Agents>,
    grant: Mutex<Grant>,
    messages: Mutex<Allowance>,
    lists: Mutex<Allowance>,
    opens: Mutex<Allowance>,
    asks: Asks,
    changes: Changes,
    shown: Shown,
    /// Held while a message goes in, so two never mix in one terminal.
    sending: Mutex<()>,
    /// Whether the editor holds unsaved files, as its own side last said. It decides only
    /// what the owner is asked before the editor closes.
    unsaved: Mutex<Option<(bool, Instant)>>,
    /// The server's temp folder, where the private index of a command is.
    tmp: PathBuf,
    git: OnceLock<Arc<dyn OwnGit>>,
    desk: Desk,
}

/// The editor's way to the host for one launch of one project: a socket in the server's temp
/// folder and a capability file that is good for one exchange. Dropping it removes both and
/// ends the access.
pub struct Bridge {
    served: Arc<Served>,
    socket: PathBuf,
    closed: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

fn random() -> io::Result<Token> {
    let mut bytes = [0_u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| io::Error::other("editor_token_entropy"))?;
    Ok(bytes)
}

fn hex(token: &Token) -> String {
    token.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn absent(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

impl Bridge {
    /// Opens a launch's bridge. Inputs: the project's private editor folder, the server's
    /// temp folder, the project's id and canonical folder, and the host's agents.
    ///
    /// # Errors
    ///
    /// When the capability file or the socket cannot be made new.
    pub fn open(
        folder: &Path,
        tmp: &Path,
        project: &str,
        root: &Path,
        agents: Arc<dyn Agents>,
    ) -> io::Result<Self> {
        let token = random()?;
        let capability = folder.join(CAPABILITY);
        absent(fs::remove_file(&capability))?;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&capability)?
            .write_all(hex(&token).as_bytes())?;
        let socket = tmp.join(BRIDGE_SOCKET);
        absent(fs::remove_file(&socket))?;
        let listener = spawn_gate::bind_unix_std(&socket)?;
        listener.set_nonblocking(true)?;
        let served = Arc::new(Served {
            project: project.to_owned(),
            root: root.to_path_buf(),
            capability,
            agents,
            grant: Mutex::new(Grant {
                capability: token,
                session: None,
                ended: false,
            }),
            messages: Mutex::new(Allowance::full(MESSAGES, Instant::now())),
            lists: Mutex::new(Allowance::full(LISTS, Instant::now())),
            opens: Mutex::new(Allowance::full(OPENS, Instant::now())),
            asks: Asks::default(),
            changes: Changes::new(Instant::now()),
            shown: Shown::default(),
            sending: Mutex::default(),
            unsaved: Mutex::default(),
            tmp: tmp.to_path_buf(),
            git: OnceLock::new(),
            desk: Desk::new(Instant::now()),
        });
        let closed = Arc::new(AtomicBool::new(false));
        let thread = {
            let (served, closed) = (Arc::clone(&served), Arc::clone(&closed));
            std::thread::Builder::new()
                .name("editor-bridge".to_owned())
                .spawn(move || accept(&listener, &served, &closed))?
        };
        Ok(Self {
            served,
            socket,
            closed,
            thread: Some(thread),
        })
    }

    /// Lets this launch's editor ask for what its own git may not do. Input: what does it.
    pub(crate) fn serves_git(&self, git: Arc<dyn OwnGit>) {
        let _ = self.served.git.set(git);
    }

    /// The socket the extension connects to.
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// Whether the editor says it holds unsaved files. Output: none while it has said nothing,
    /// and once what it last said is too old.
    pub fn unsaved(&self) -> Option<bool> {
        self.unsaved_at(Instant::now())
    }

    /// [`Self::unsaved`] as of this time.
    fn unsaved_at(&self, now: Instant) -> Option<bool> {
        let (unsaved, said) = (*locked(&self.served.unsaved))?;
        (now.saturating_duration_since(said) < UNSAVED_KEPT).then_some(unsaved)
    }

    /// What serves this launch, for the host's own asks of its editor.
    pub(crate) fn served(&self) -> Arc<Served> {
        Arc::clone(&self.served)
    }

    /// The file the capability is read from, gone after its first use.
    pub fn capability(&self) -> &Path {
        &self.served.capability
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.served.grant().ended = true;
        self.served.asks.end();
        self.served.changes.page.end();
        self.served.shut_every();
        self.served.desk.end();
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.thread.take().map(JoinHandle::join);
        for left in [&self.socket, &self.served.capability] {
            let _ = fs::remove_file(left);
        }
    }
}

fn accept(listener: &UnixListener, served: &Arc<Served>, closed: &AtomicBool) {
    let open = Arc::new(AtomicUsize::new(0));
    while !closed.load(Ordering::SeqCst) {
        let Ok(stream) = spawn_gate::accept_unix_std(listener) else {
            served.sweep(Instant::now());
            served.desk.sweep(Instant::now());
            std::thread::sleep(POLL);
            continue;
        };
        if open.fetch_add(1, Ordering::SeqCst) >= CONNECTIONS_MAX {
            open.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let (served, left) = (Arc::clone(served), Arc::clone(&open));
        let spawned = std::thread::Builder::new()
            .name("editor-bridge-call".to_owned())
            .spawn(move || {
                served.exchange(stream);
                left.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            open.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// Fills `into` before `deadline`, whatever pace the peer writes at.
fn filled(stream: &mut UnixStream, into: &mut [u8], deadline: Instant) -> Option<()> {
    let mut read = 0;
    while read < into.len() {
        let left = deadline.checked_duration_since(Instant::now())?;
        stream
            .set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .ok()?;
        match stream.read(&mut into[read..]) {
            Ok(0) | Err(_) => return None,
            Ok(count) => read += count,
        }
    }
    Some(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    name: String,
    args: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nothing {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    agent: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answered {
    ask: u64,
    done: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unsaved {
    unsaved: bool,
}

const INVALID: &str = "ide_request_invalid";

fn read<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|_| INVALID.to_owned())
}

/// The bytes of one reply frame.
fn reply(answered: Result<Value, String>) -> Vec<u8> {
    let reply = match answered {
        Ok(data) => json!({"kind": "ok", "data": data}),
        Err(code) => json!({"kind": "rejected", "code": code}),
    };
    reply.to_string().into_bytes()
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Served {
    fn grant(&self) -> MutexGuard<'_, Grant> {
        locked(&self.grant)
    }

    fn exchange(self: &Arc<Self>, mut stream: UnixStream) {
        let deadline = Instant::now() + EXCHANGE;
        if stream.set_nonblocking(false).is_err()
            || stream.set_write_timeout(Some(EXCHANGE)).is_err()
        {
            return;
        }
        let mut hello = [0_u8; HELLO.len() + TOKEN_BYTES];
        let mut length = [0_u8; 4];
        if filled(&mut stream, &mut hello, deadline).is_none()
            || !hello.starts_with(HELLO)
            || filled(&mut stream, &mut length, deadline).is_none()
        {
            return;
        }
        let mut token = Token::default();
        token.copy_from_slice(&hello[HELLO.len()..]);
        let length = usize::try_from(u32::from_be_bytes(length)).unwrap_or(usize::MAX);
        let answered = if (1..=FRAME_BYTES_MAX).contains(&length) {
            let mut body = vec![0; length];
            if filled(&mut stream, &mut body, deadline).is_none() {
                return;
            }
            serde_json::from_slice::<Call>(&body)
                .map_err(|_| INVALID.to_owned())
                .and_then(|call| self.answer(&token, call))
        } else {
            Err(INVALID.to_owned())
        };
        let mut body = reply(answered);
        if body.len() > FRAME_BYTES_MAX {
            body = reply(Err("ide_reply_too_large".to_owned()));
        }
        let Ok(length) = u32::try_from(body.len()) else {
            return;
        };
        let _ = stream
            .write_all(&length.to_be_bytes())
            .and_then(|()| stream.write_all(&body));
    }

    fn answer(self: &Arc<Self>, token: &Token, call: Call) -> Result<Value, String> {
        if let Some(session) = self.admit(token, &call.name)? {
            let Nothing {} = read(call.args)?;
            return Ok(json!({"token": hex(&session)}));
        }
        match call.name.as_str() {
            "ide.agents" => {
                let Nothing {} = read(call.args)?;
                if !locked(&self.lists).take(Instant::now()) {
                    return Err("ide_lists_too_many".to_owned());
                }
                self.listed()
            }
            "ide.agent_message" => self.message(read(call.args)?),
            "ide.unsaved" => {
                let Unsaved { unsaved } = read(call.args)?;
                *locked(&self.unsaved) = Some((unsaved, Instant::now()));
                Ok(Value::Null)
            }
            "ide.edit" => self.edit(read(call.args)?),
            "ide.changes" => self.change_list(read(call.args)?),
            "ide.change_files" => self.change_files(&read(call.args)?),
            "ide.change_text" => self.change_text(&read(call.args)?),
            "ide.accept" => self.change_accept(read(call.args)?),
            "ide.discard" => self.change_discard(&read(call.args)?),
            "ide.restore" => self.change_restore(&read(call.args)?),
            "ide.change_comment" => self.change_comment(&read(call.args)?),
            "ide.open_changes" => {
                let Nothing {} = read(call.args)?;
                self.open_changes()
            }
            "ide.next" => {
                let Nothing {} = read(call.args)?;
                Ok(self.asks.take(HOLD))
            }
            "ide.answered" => {
                let Answered { ask, done } = read(call.args)?;
                self.asks.answer(ask, done)?;
                Ok(Value::Null)
            }
            name => {
                if let Some(word) = name.strip_prefix("ide.git_") {
                    return self.git(word, call.args);
                }
                match name.strip_prefix("ide.terminal_") {
                    Some(word) => self.terminal(word, call.args),
                    None => Err(INVALID.to_owned()),
                }
            }
        }
    }

    /// Lets one call through. The capability passes once, as `ide.session`, and is answered
    /// with the session that every later call carries; offered again it ends both. Inputs:
    /// the token and the call's name. Output: the new session, or none for a call of it.
    fn admit(&self, token: &Token, name: &str) -> Result<Option<Token>, String> {
        let refuse = |code: &str| Err(code.to_owned());
        let mut grant = self.grant();
        if same(token, &grant.capability) {
            if grant.session.is_some() {
                grant.ended = true;
                return refuse("ide_session_taken");
            }
            if grant.ended {
                return refuse("ide_capability_refused");
            }
            if name != SESSION {
                return refuse("ide_session_required");
            }
            let session = random().map_err(|_| "ide_session_unavailable".to_owned())?;
            if absent(fs::remove_file(&self.capability)).is_err() {
                grant.ended = true;
                return refuse("ide_session_unavailable");
            }
            grant.session = Some(session);
            return Ok(Some(session));
        }
        match grant.session {
            Some(session) if !grant.ended && same(token, &session) => match name {
                SESSION => refuse(INVALID),
                _ => Ok(None),
            },
            _ => refuse("ide_capability_refused"),
        }
    }

    /// The launch project's agents, those not ended first and the newest first within each,
    /// each with its worktree while it has one.
    fn listed(&self) -> Result<Value, String> {
        let mut agents = self.agents.listed(&self.project)?;
        let open = |agent: &Agent| ["running", "stopped"].contains(&agent.state.as_str());
        agents.sort_by_key(|agent| {
            let running = agent.state == "running";
            std::cmp::Reverse((running, open(agent), agent.started_ms))
        });
        agents.truncate(LISTED_MAX);
        let worktrees = self
            .root
            .join(kernel_common::names::CRAZYAGENT_DIRECTORY)
            .join("worktrees");
        let rows = agents.into_iter().map(|agent| {
            let worktree = worktrees.join(&agent.id);
            json!({
                "id": agent.id,
                "name": titled(&agent.task, &agent.id),
                "harness": agent.harness,
                "state": agent.state,
                "terminal": agent.terminal,
                "worktree": worktree.is_dir().then_some(worktree),
            })
        });
        Ok(rows.collect())
    }

    /// Sends a message to an agent of the launch's project, marked as the editor's.
    fn message(&self, message: Message) -> Result<Value, String> {
        let Message { agent, text } = message;
        self.send(&agent, &text)
    }

    /// Sends a text to an agent of the launch's project, under the line that says who wrote it.
    fn send(&self, agent: &str, text: &str) -> Result<Value, String> {
        let framed = framed(text).ok_or("ide_message_invalid")?;
        if !locked(&self.messages).take(Instant::now()) {
            return Err("ide_messages_too_many".to_owned());
        }
        let _one = locked(&self.sending);
        let listed = self.agents.listed(&self.project)?;
        if !listed.iter().any(|one| one.id == agent) {
            return Err("ide_agent_unknown".to_owned());
        }
        self.agents.sent(agent, framed)?;
        Ok(json!({"agent": agent}))
    }
}

/// An agent's name as the editor shows it: the first line of its task, or its id.
fn titled(task: &str, id: &str) -> String {
    let first = task.lines().next();
    first
        .filter(|line| !line.trim().is_empty())
        .unwrap_or(id)
        .chars()
        .take(NAME_CHARS_MAX)
        .collect()
}

/// Whether two tokens are equal, in the same time wherever they differ.
fn same(left: &Token, right: &Token) -> bool {
    left.iter()
        .zip(right)
        .fold(0, |differs, (one, other)| differs | (one ^ other))
        == 0
}

/// A message as the agent reads it: the frame line, then each line of the text quoted, with
/// every control character but the tab taken out. None for a blank or over long text.
fn framed(text: &str) -> Option<String> {
    if text.len() > TEXT_BYTES_MAX || text.trim().is_empty() || text.lines().count() > LINES_MAX {
        return None;
    }
    let mut framed = FRAME_WORDS.to_owned();
    for line in text.split(['\n', '\r', '\u{2028}', '\u{2029}']) {
        let clean: String = line
            .chars()
            .filter(|found| !found.is_control() || *found == '\t')
            .collect();
        if !clean.is_empty() {
            framed.push_str("\n> ");
            framed.push_str(&clean);
        }
    }
    (framed.len() <= TASK_BYTES_MAX).then_some(framed)
}
