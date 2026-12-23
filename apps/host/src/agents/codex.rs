use std::collections::VecDeque;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use kernel_processes::exec::{Owner, RunId, Runs};
use serde_json::{Value, json};

use super::write_line;

/// The most messages that wait for the running turn to end.
pub(super) const WAITING_MAX: usize = 16;

/// The most bytes of one unfinished line of the app server; a longer line is skipped.
const LINE_BYTES_MAX: usize = 4 * 1024 * 1024;

/// How often the pump looks for new output.
const PUMP_EVERY: Duration = Duration::from_millis(20);

const INITIALIZE_ID: u64 = 1;
const THREAD_ID: u64 = 2;

/// The refusal of an app server that does not answer as this driver asked.
const PROTOCOL_REFUSED: &str = "agents_codex_protocol";

/// Where the one thread of a Codex run stands.
#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Initializing,
    Threading,
    Idle,
    Starting { id: u64, interrupt: bool },
    Active { turn: String },
}

/// The app-server conversation of one Codex agent: it holds no process, takes each frame
/// the server prints and answers the frames to write back.
#[derive(Debug)]
pub(super) struct Protocol {
    cwd: String,
    next: u64,
    phase: Phase,
    thread: String,
    waiting: VecDeque<String>,
}

impl Protocol {
    /// A conversation for one working folder. Inputs: the folder and the task, which starts
    /// the first turn once the thread is open. Output: the conversation and its first frame.
    pub(super) fn new(cwd: String, task: String) -> (Self, Value) {
        let protocol = Self {
            cwd,
            next: THREAD_ID + 1,
            phase: Phase::Initializing,
            thread: String::new(),
            waiting: VecDeque::from([task]),
        };
        let first = json!({
            "id": INITIALIZE_ID,
            "method": "initialize",
            "params": {
                "clientInfo": { "name": "crazyagent", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "experimentalApi": false, "requestAttestation": false },
            },
        });
        (protocol, first)
    }

    /// Takes one frame of the server. Output: the frames to write, or the refusal of a
    /// server that failed the handshake or opened a thread with other powers than asked.
    pub(super) fn receive(&mut self, frame: &Value) -> Result<Vec<Value>, &'static str> {
        let method = frame.get("method").and_then(Value::as_str);
        let id = frame.get("id").filter(|id| !id.is_null());
        match (method, id) {
            (Some(method), Some(id)) => Ok(vec![denied(method, id)]),
            (Some(method), None) => Ok(self.notified(method, &frame["params"])),
            (None, Some(id)) => self.answered(id.as_u64(), frame),
            (None, None) => Ok(Vec::new()),
        }
    }

    /// Queues a message of the owner. Output: the frames to write, or a refusal when too
    /// many messages wait.
    pub(super) fn say(&mut self, text: String) -> Result<Vec<Value>, &'static str> {
        if self.waiting.len() >= WAITING_MAX {
            return Err("agents_messages_full");
        }
        self.waiting.push_back(text);
        Ok(self.turn().into_iter().collect())
    }

    /// Stops the running turn, or the one being started. Output: the frames to write.
    pub(super) fn interrupt(&mut self) -> Vec<Value> {
        match &mut self.phase {
            Phase::Starting { interrupt, .. } => {
                *interrupt = true;
                Vec::new()
            }
            Phase::Active { turn } => {
                let turn = turn.clone();
                vec![self.interruption(&turn)]
            }
            _ => Vec::new(),
        }
    }

    fn interruption(&mut self, turn: &str) -> Value {
        let id = self.id();
        json!({
            "id": id,
            "method": "turn/interrupt",
            "params": { "threadId": self.thread, "turnId": turn },
        })
    }

    fn id(&mut self) -> u64 {
        let id = self.next;
        self.next += 1;
        id
    }

    /// The `turn/start` of the oldest waiting message, when the thread is idle.
    fn turn(&mut self) -> Option<Value> {
        if self.phase != Phase::Idle {
            return None;
        }
        let text = self.waiting.pop_front()?;
        let id = self.id();
        self.phase = Phase::Starting {
            id,
            interrupt: false,
        };
        Some(json!({
            "id": id,
            "method": "turn/start",
            "params": {
                "threadId": self.thread,
                "input": [{ "type": "text", "text": text, "text_elements": [] }],
            },
        }))
    }

    fn started(&mut self, turn: &str) -> Vec<Value> {
        let Phase::Starting { interrupt, .. } = self.phase else {
            return Vec::new();
        };
        self.phase = Phase::Active {
            turn: turn.to_owned(),
        };
        if interrupt {
            vec![self.interruption(turn)]
        } else {
            Vec::new()
        }
    }

    fn notified(&mut self, method: &str, params: &Value) -> Vec<Value> {
        if params["threadId"].as_str() != Some(self.thread.as_str()) || self.thread.is_empty() {
            return Vec::new();
        }
        match (method, params["turn"]["id"].as_str()) {
            ("turn/started", Some(turn)) => self.started(turn),
            ("turn/completed", Some(_)) => {
                self.phase = Phase::Idle;
                self.turn().into_iter().collect()
            }
            _ => Vec::new(),
        }
    }

    fn answered(&mut self, id: Option<u64>, frame: &Value) -> Result<Vec<Value>, &'static str> {
        let result = &frame["result"];
        match (&self.phase, id) {
            (Phase::Initializing, Some(INITIALIZE_ID)) => {
                if !result.is_object() {
                    return Err(PROTOCOL_REFUSED);
                }
                self.phase = Phase::Threading;
                Ok(vec![
                    json!({ "method": "initialized" }),
                    json!({
                        "id": THREAD_ID,
                        "method": "thread/start",
                        "params": {
                            "cwd": self.cwd,
                            "approvalPolicy": "never",
                            "approvalsReviewer": "user",
                            "sandbox": "danger-full-access",
                        },
                    }),
                ])
            }
            (Phase::Threading, Some(THREAD_ID)) => {
                let thread = result["thread"]["id"].as_str().unwrap_or_default();
                if thread.is_empty()
                    || result["cwd"].as_str() != Some(self.cwd.as_str())
                    || result["approvalPolicy"] != "never"
                    || result["approvalsReviewer"] != "user"
                    || result["sandbox"]["type"] != "dangerFullAccess"
                {
                    return Err(PROTOCOL_REFUSED);
                }
                self.thread = thread.to_owned();
                self.phase = Phase::Idle;
                Ok(self.turn().into_iter().collect())
            }
            (Phase::Starting { id: asked, .. }, Some(id)) if *asked == id => {
                match result["turn"]["id"].as_str() {
                    Some(turn) => {
                        let turn = turn.to_owned();
                        Ok(self.started(&turn))
                    }
                    None => {
                        self.phase = Phase::Idle;
                        Ok(self.turn().into_iter().collect())
                    }
                }
            }
            _ => Ok(Vec::new()),
        }
    }
}

/// The answer to a request of the server: nothing is approved, and a request this driver
/// does not know is refused. Inputs: the method and the request's id. Output: the frame.
fn denied(method: &str, id: &Value) -> Value {
    match method {
        "item/permissions/requestApproval" => {
            json!({ "id": id, "result": { "permissions": {}, "scope": "turn" } })
        }
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({ "id": id, "result": { "decision": "decline" } })
        }
        _ => json!({
            "id": id,
            "error": { "code": -32601, "message": "unsupported native request" },
        }),
    }
}

/// Splits a run's output into whole lines, skipping the rest of any line that lost bytes or
/// grew past the bound.
#[derive(Debug, Default)]
pub(super) struct Lines {
    partial: Vec<u8>,
    skipping: bool,
}

impl Lines {
    /// Takes the next bytes. Inputs: the bytes and whether bytes before them were lost.
    /// Output: the whole lines they end.
    pub(super) fn push(&mut self, data: &[u8], lost: bool) -> Vec<Vec<u8>> {
        if lost {
            self.partial.clear();
            self.skipping = true;
        }
        let mut lines = Vec::new();
        for byte in data {
            if *byte == b'\n' {
                if !std::mem::take(&mut self.skipping) {
                    lines.push(std::mem::take(&mut self.partial));
                }
            } else if !self.skipping {
                self.partial.push(*byte);
                if self.partial.len() > LINE_BYTES_MAX {
                    self.partial.clear();
                    self.skipping = true;
                }
            }
        }
        lines
    }
}

/// The driven Codex of one live agent. A thread reads the run's output and answers the
/// server until the output ends or this value is dropped.
pub(super) struct Session {
    protocol: Arc<Mutex<Protocol>>,
    runs: Arc<Runs>,
    owner: Owner,
    run: RunId,
    _alive: mpsc::Sender<()>,
}

fn locked(protocol: &Mutex<Protocol>) -> MutexGuard<'_, Protocol> {
    protocol.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    /// Opens the conversation with a started app server and drives its first turn. Inputs:
    /// the run table, the run and its owner, the working folder and the task. Output: the
    /// session, or the refusal of the first write or of the pump's thread.
    pub(super) fn start(
        runs: Arc<Runs>,
        owner: Owner,
        run: RunId,
        cwd: String,
        task: String,
    ) -> Result<Self, &'static str> {
        let (protocol, first) = Protocol::new(cwd, task);
        write_line(&runs, owner, run, &first)?;
        let protocol = Arc::new(Mutex::new(protocol));
        let (alive, ended) = mpsc::channel::<()>();
        let (pumped, table) = (Arc::clone(&protocol), Arc::clone(&runs));
        std::thread::Builder::new()
            .name("codex-pump".into())
            .spawn(move || {
                let mut lines = Lines::default();
                let mut from = 0;
                while ended.recv_timeout(PUMP_EVERY) == Err(RecvTimeoutError::Timeout) {
                    let Ok(read) = table.read(owner, run, from) else {
                        return;
                    };
                    from = read.next;
                    for line in lines.push(&read.data, read.dropped > 0) {
                        if let Err(code) = answer(&pumped, &table, owner, run, &line) {
                            eprintln!("{code}");
                            let _ = table.stop(owner, run);
                            return;
                        }
                    }
                    if read.ended && read.data.is_empty() {
                        return;
                    }
                }
            })
            .map_err(|_| "agents_thread_failed")?;
        Ok(Self {
            protocol,
            runs,
            owner,
            run,
            _alive: alive,
        })
    }

    /// Sends the owner's message as the next turn.
    pub(super) fn say(&self, text: &str) -> Result<(), &'static str> {
        let mut protocol = locked(&self.protocol);
        for frame in protocol.say(text.to_owned())? {
            write_line(&self.runs, self.owner, self.run, &frame)?;
        }
        Ok(())
    }

    /// Stops the running turn.
    pub(super) fn interrupt(&self) -> Result<(), &'static str> {
        let mut protocol = locked(&self.protocol);
        for frame in protocol.interrupt() {
            write_line(&self.runs, self.owner, self.run, &frame)?;
        }
        Ok(())
    }
}

/// Feeds one line to the conversation and writes its answers. A line that is no JSON object,
/// such as a log line on the shared output, is passed over.
fn answer(
    protocol: &Mutex<Protocol>,
    runs: &Runs,
    owner: Owner,
    run: RunId,
    line: &[u8],
) -> Result<(), &'static str> {
    let Ok(frame @ Value::Object(_)) = serde_json::from_slice(line) else {
        return Ok(());
    };
    let mut protocol = locked(protocol);
    for reply in protocol.receive(&frame)? {
        write_line(runs, owner, run, &reply)?;
    }
    Ok(())
}
