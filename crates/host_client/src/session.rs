use crate::picker;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bus_gateway::listener;
use bus_gateway::owner_client::packet::owner_packet;
use bus_gateway::owner_client::{open_root, read_capability};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

mod owner;

pub use owner::KEY_BYTES_MAX;

/// Shows a folder dialog and waits for the owner. Input: what the folder is for. Output: the
/// picked path, none when the owner cancelled, or a plain code.
pub type Picker = dyn Fn(picker::Title) -> Result<Option<String>, &'static str> + Send + Sync;

/// The most sessions held at once, the host's own session table size.
pub const SESSIONS_MAX: usize = 32;

/// The most exchanges with the host in flight at once, half of what the host serves.
pub const EXCHANGES_MAX: usize = 8;

/// The most bytes of a capability name.
const CAPABILITY_BYTES_MAX: usize = 128;

/// The plugin whose session the connect probe opens and closes.
const PROBE_PLUGIN: &str = "keys-help";

/// The capability file slot of the desktop app.
/// The owner slot whose capability the desktop shell reads.
pub const DESKTOP_SLOT: u8 = 1;

/// The owner client slot of the terminal, whose capability the host writes first.
/// The owner slot whose capability the terminal app reads.
pub const TERMINAL_SLOT: u8 = 0;

/// How long one exchange may take and how long a read waits before its one retry.
#[derive(Clone, Copy)]
pub struct Timing {
    pub exchange: Duration,
    pub retry: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            exchange: Duration::from_millis(listener::EXCHANGE_MS),
            retry: Duration::from_millis(100),
        }
    }
}

/// What the last exchanges with a serving host showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Starting,
    Connected,
    HostSilent,
    Refused,
    WireMismatch,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Connected => "connected",
            Self::HostSilent => "host_silent",
            Self::Refused => "refused",
            Self::WireMismatch => "wire_mismatch",
        }
    }
}

/// Why an exchange gave no usable reply.
#[derive(Debug, PartialEq, Eq)]
pub enum Lost {
    /// The host, or the shell's own check, refused with a fixed code.
    Refused(String),
    /// The request never reached the host.
    NotSent(&'static str),
    /// The request may have reached the host and no reply frame came back.
    NoFrame(&'static str),
}

impl Lost {
    /// The fixed code of the loss.
    pub fn code(&self) -> &str {
        match self {
            Self::Refused(code) => code,
            Self::NotSent(code) | Self::NoFrame(code) => code,
        }
    }
}

/// The export of a plugin a host call comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Render,
    Act,
}

impl Phase {
    /// The phase of its wire word, or none.
    pub fn of(word: &str) -> Option<Self> {
        match word {
            "render" => Some(Self::Render),
            "act" => Some(Self::Act),
            _ => None,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Render => "render",
            Self::Act => "act",
        }
    }
}

/// One plugin's session: its id once opened, and a count of the releases that end waiting calls.
#[derive(Default)]
pub struct Slot {
    id: tokio::sync::Mutex<Option<Zeroizing<String>>>,
    generation: AtomicU64,
}

/// A plugin call waiting to be sent: its slot and the release count it began under.
struct Waiting {
    slot: Arc<Slot>,
    generation: u64,
}

impl Waiting {
    /// Whether the call may still be sent: its plugin not released since, and the host not
    /// known to be silent.
    fn check(&self, state: State) -> Result<(), Lost> {
        if self.slot.generation.load(Ordering::SeqCst) != self.generation {
            return Err(Lost::Refused("sdk_call_ended".to_owned()));
        }
        if state == State::HostSilent {
            return Err(Lost::NotSent("host_unanswered"));
        }
        Ok(())
    }
}

/// The shell's sessions with its host. The owner capability, every token and every session id
/// stay inside; nothing here returns one.
pub struct Session {
    host: Mutex<Result<PathBuf, String>>,
    exited: Box<dyn Fn() -> bool + Send + Sync>,
    state: Mutex<State>,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    permits: Semaphore,
    timing: Timing,
    asks: Mutex<owner::Asks>,
    picker: Arc<Picker>,
    pages: Mutex<HashMap<String, u64>>,
    owner: u8,
}

/// Locks a table whose every write is a whole value, so a poisoned lock still holds one.
fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a text is a plugin's bundle name: 1 to 64 of a-z, 0-9 and `-`.
pub fn is_plugin_name(name: &str) -> bool {
    let spelled = |letter: u8| matches!(letter, b'a'..=b'z' | b'0'..=b'9' | b'-');
    matches!(name.len(), 1..=64) && name.bytes().all(spelled)
}

/// A refusal code as the host words one, so no reply byte of another shape reaches the page.
fn code_of(value: &Value) -> Lost {
    let code = value.as_str().filter(|code| {
        (1..=64).contains(&code.len())
            && code
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
    });
    Lost::Refused(code.unwrap_or("host_reply_malformed").to_owned())
}

/// The reply a plugin reads for a call that the bus did not complete.
/// Whether a call's words may go on the wire.
fn is_call(plugin: &str, capability: &str, input: &Value) -> bool {
    is_plugin_name(plugin)
        && (1..=CAPABILITY_BYTES_MAX).contains(&capability.len())
        && input.is_object()
}

fn failed(code: &str) -> Value {
    json!({ "refused": { "kind": "failed", "code": code } })
}

/// The page's answer for a reply the host sent. Input: the reply. Output: `reply` and
/// `uncertain`.
fn answer_of_value(mut value: Value) -> Value {
    let reply = if let Some(output) = value.get_mut("output") {
        json!({ "ok": output.take() })
    } else if value["refusal"].is_object() {
        json!({ "refused": value["refusal"].take() })
    } else {
        failed(code_of(&value["refused"]).code())
    };
    json!({ "reply": reply, "uncertain": false })
}

/// The page's answer for a call that got no reply, uncertain only for an `act` that was sent.
fn answer_of_lost(phase: Phase, lost: &Lost) -> Value {
    let uncertain = phase == Phase::Act && matches!(lost, Lost::NoFrame(_));
    json!({ "reply": failed(lost.code()), "uncertain": uncertain })
}

/// The page's answer for one sent `act`. Input: the reply bytes or why none came.
fn answer_of(sent: Result<Zeroizing<Vec<u8>>, Lost>) -> Value {
    let value = sent.and_then(|bytes| {
        serde_json::from_slice(&bytes).map_err(|_| Lost::Refused("host_reply_malformed".to_owned()))
    });
    match value {
        Ok(value) => answer_of_value(value),
        Err(lost) => answer_of_lost(Phase::Act, &lost),
    }
}

/// The one field a handshake reply must carry: 64 hex digits under `key`, borrowed from the
/// reply so the secret is copied nowhere else.
fn secret_of<'a>(reply: &'a [u8], key: &str) -> Result<&'a str, Lost> {
    let malformed = || Lost::Refused("host_reply_malformed".to_owned());
    let fields: HashMap<&str, &str> = serde_json::from_slice(reply).map_err(|_| malformed())?;
    if let Some(code) = fields.get("refused") {
        return Err(code_of(&Value::from(*code)));
    }
    fields
        .get(key)
        .copied()
        .filter(|secret| secret.len() == 64 && secret.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(malformed)
}

fn lost(error: &io::Error) -> Lost {
    use io::ErrorKind::{NotFound, PermissionDenied};
    if matches!(
        error.kind(),
        NotFound | PermissionDenied | io::ErrorKind::ConnectionRefused
    ) {
        return Lost::NotSent("host_connect_failed");
    }
    Lost::NoFrame(match error.to_string().as_str() {
        "reply_truncated" => "reply_truncated",
        "invalid_frame_length" => "invalid_frame_length",
        "reply_too_long" => "reply_too_long",
        "exchange_timed_out" => "exchange_timed_out",
        _ => "host_unanswered",
    })
}

impl Session {
    /// The sessions over a host that serves at `host`, or that never started for the reason
    /// given. `exited` says whether the started host has since ended.
    pub fn new(
        host: Result<PathBuf, String>,
        exited: Box<dyn Fn() -> bool + Send + Sync>,
        timing: Timing,
    ) -> Self {
        Self {
            host: Mutex::new(host),
            exited,
            state: Mutex::new(State::Starting),
            slots: Mutex::new(HashMap::new()),
            permits: Semaphore::new(EXCHANGES_MAX),
            timing,
            asks: Mutex::default(),
            picker: Arc::new(picker::choose),
            pages: Mutex::default(),
            owner: DESKTOP_SLOT,
        }
    }

    /// The same session introducing itself as the terminal client. Output: the session.
    pub fn for_terminal(mut self) -> Self {
        self.owner = TERMINAL_SLOT;
        self
    }

    /// The same sessions with another folder dialog, such as the one of the library that draws
    /// the app's window. Input: the dialog, which waits for the owner on a thread of its own.
    /// Output: the sessions.
    pub fn with_picker(self, picker: Arc<Picker>) -> Self {
        Self { picker, ..self }
    }

    /// Reaches the host that serves at `endpoint` from now on, such as one started after the
    /// first did not.
    pub fn serve(&self, endpoint: PathBuf) {
        *lock(&self.host) = Ok(endpoint);
    }

    /// Where the host serves, or none when none started.
    fn endpoint(&self) -> Option<PathBuf> {
        lock(&self.host).as_ref().ok().cloned()
    }

    /// What the last exchanges showed.
    pub fn state(&self) -> State {
        *lock(&self.state)
    }

    fn set(&self, state: State) {
        *lock(&self.state) = state;
    }

    /// The link as the page draws it, with no probe: `state`, `connected` and `failure`, the
    /// reason a host never started.
    pub fn link(&self) -> Value {
        let host = lock(&self.host);
        let (state, failure) = match &*host {
            Err(reason) => ("host_failed", Some(reason.as_str())),
            Ok(_) if (self.exited)() => ("host_stopped", None),
            Ok(_) => (self.state().name(), None),
        };
        json!({ "state": state, "connected": state == "connected", "failure": failure })
    }

    /// Runs the connect probe, then answers as [`Session::link`] does.
    pub async fn status(&self) -> Value {
        if self.endpoint().is_some() && !(self.exited)() {
            self.probe().await;
        }
        self.link()
    }

    /// Opens and closes a session of the probe plugin, which leaves the state it found.
    async fn probe(&self) {
        let Ok(id) = self.open_session(PROBE_PLUGIN).await else {
            return;
        };
        self.send_close(&id).await;
    }

    /// Asks a silent host for any frame, with the close of a session nobody holds. A frame
    /// moves the state back to connected.
    pub async fn wake(&self) {
        self.send_close(&"0".repeat(64)).await;
    }

    async fn send_close(&self, id: &str) {
        let body = Zeroizing::new(format!(r#"{{"op":"close","session":"{id}"}}"#));
        let _ = self.read(body.as_bytes(), None).await;
    }

    /// One exchange under one of the permits. A plugin call is checked again once its permit
    /// is held, so one that waited past its release or the host's silence is never sent. A
    /// frame marks the host connected.
    async fn send(&self, body: &[u8], call: Option<&Waiting>) -> Result<Zeroizing<Vec<u8>>, Lost> {
        let Some(endpoint) = self.endpoint() else {
            return Err(Lost::NotSent("host_connect_failed"));
        };
        if body.len() > listener::FRAME_BYTES_MAX {
            return Err(Lost::Refused("invalid_frame_length".to_owned()));
        }
        let _permit = self.permits.acquire().await.expect("never closed");
        if let Some(call) = call {
            call.check(self.state())?;
        }
        match listener::exchange(&endpoint, body, self.timing.exchange).await {
            Ok(reply) => {
                self.set(State::Connected);
                Ok(Zeroizing::new(reply))
            }
            Err(error) => Err(lost(&error)),
        }
    }

    /// [`Session::send`] for a request safe to repeat: one retry after a loss, then the host
    /// counts as silent.
    async fn read(&self, body: &[u8], call: Option<&Waiting>) -> Result<Zeroizing<Vec<u8>>, Lost> {
        match self.send(body, call).await {
            Err(Lost::NotSent(_) | Lost::NoFrame(_)) => {}
            done => return done,
        }
        tokio::time::sleep(self.timing.retry).await;
        let again = self.send(body, call).await;
        if let Err(Lost::NotSent(_) | Lost::NoFrame(_)) = again {
            self.set(State::HostSilent);
        }
        again
    }

    /// The hello body for a plugin, its owner packet read fresh from the host's state root,
    /// since a restarted host makes new capability files.
    fn hello(&self, plugin: &str) -> Result<Zeroizing<String>, Lost> {
        const UNREADABLE: Lost = Lost::NotSent("host_capability_unreadable");
        let endpoint = self.endpoint().ok_or(UNREADABLE)?;
        let folder = endpoint.parent().ok_or(UNREADABLE)?;
        let root = open_root(folder).map_err(|_| UNREADABLE)?;
        let token = read_capability(&root, usize::from(self.owner)).map_err(|_| UNREADABLE)?;
        let packet = owner_packet(b"CAO1", self.owner, &token);
        let mut body = Zeroizing::new(String::with_capacity(256));
        body.push_str(r#"{"op":"hello","wire":"#);
        body.push_str(&listener::WIRE_VERSION.to_string());
        body.push_str(r#","packet":""#);
        for byte in packet.iter() {
            for nibble in [byte >> 4, byte & 15] {
                body.push(char::from_digit(u32::from(nibble), 16).expect("a nibble is a digit"));
            }
        }
        body.push_str(r#"","plugin":""#);
        body.push_str(plugin);
        body.push_str(r#""}"#);
        Ok(body)
    }

    /// Says hello and opens a session, once more when the host refuses the packet or the
    /// token. Output: the session id.
    async fn open_session(&self, plugin: &str) -> Result<Zeroizing<String>, Lost> {
        assert!(is_plugin_name(plugin), "a checked name goes into the hello");
        let mut again = true;
        loop {
            let hello = self.hello(plugin)?;
            let reply = self.read(hello.as_bytes(), None).await?;
            let opened = match secret_of(&reply, "token") {
                Ok(token) => {
                    let open = Zeroizing::new(format!(r#"{{"op":"open","token":"{token}"}}"#));
                    let reply = self.read(open.as_bytes(), None).await?;
                    secret_of(&reply, "session").map(|id| Zeroizing::new(id.to_owned()))
                }
                Err(refused) => Err(refused),
            };
            let Err(refused) = opened else {
                return opened;
            };
            match refused.code() {
                "hello_refused" | "session_token_refused" if again => again = false,
                "hello_refused" | "session_token_refused" => {
                    self.set(State::Refused);
                    return Err(refused);
                }
                "wire_version" => {
                    self.set(State::WireMismatch);
                    return Err(refused);
                }
                _ => return Err(refused),
            }
        }
    }

    /// The plugin's slot, made on its first use.
    pub fn slot(&self, plugin: &str) -> Result<Arc<Slot>, Lost> {
        let mut slots = lock(&self.slots);
        if !slots.contains_key(plugin) && slots.len() >= SESSIONS_MAX {
            return Err(Lost::Refused("session_limit".to_owned()));
        }
        let slot = slots.entry(plugin.to_owned()).or_default();
        let slot = Arc::clone(slot);
        assert!(slots.len() <= SESSIONS_MAX);
        Ok(slot)
    }

    /// Sends one request under a plugin's session, opening it first when there is none, and
    /// once more under a new session when the host forgot the old one, which it says before it
    /// runs anything. An `act` is otherwise sent exactly once.
    ///
    /// `request` builds the body from the session id. Output: the reply's JSON.
    pub async fn on_session(
        &self,
        plugin: &str,
        phase: Phase,
        request: impl Fn(&str) -> Zeroizing<String>,
    ) -> Result<Value, Lost> {
        self.on_session_apart(plugin, plugin, phase, request).await
    }

    /// [`Self::on_session`] with a session held under `key`, which a release of the plugin's
    /// own session leaves open. Inputs: the key, the plugin the session is opened as, the
    /// phase and the body builder. Output: the reply's JSON.
    ///
    /// # Errors
    ///
    /// How the request was lost.
    pub async fn on_session_apart(
        &self,
        key: &str,
        plugin: &str,
        phase: Phase,
        request: impl Fn(&str) -> Zeroizing<String>,
    ) -> Result<Value, Lost> {
        let slot = self.slot(key)?;
        let call = Waiting {
            generation: slot.generation.load(Ordering::SeqCst),
            slot,
        };
        let mut reopened = false;
        loop {
            let id = {
                let mut held = call.slot.id.lock().await;
                call.check(self.state())?;
                match held.as_ref() {
                    Some(id) => id.clone(),
                    None => {
                        let id = self.open_session(plugin).await.map_err(|lost| match lost {
                            Lost::NoFrame(code) => Lost::NotSent(code),
                            other => other,
                        })?;
                        *held = Some(id.clone());
                        id
                    }
                }
            };
            let body = request(&id);
            let sent = match phase {
                Phase::Render => self.read(body.as_bytes(), Some(&call)).await,
                Phase::Act => self.act_once(&body, &call).await,
            };
            let value: Value = serde_json::from_slice(&sent?)
                .map_err(|_| Lost::Refused("host_reply_malformed".to_owned()))?;
            if value["refused"] != "session_unknown" || reopened {
                return Ok(value);
            }
            reopened = true;
            let mut held = call.slot.id.lock().await;
            if held.as_deref() == Some(&*id) {
                *held = None;
            }
        }
    }

    /// Sends one `act` request once. A missing reply frame marks the host silent. Inputs: the
    /// body and the call's wait. Output: the reply bytes.
    async fn act_once(&self, body: &str, call: &Waiting) -> Result<Zeroizing<Vec<u8>>, Lost> {
        let sent = self.send(body.as_bytes(), Some(call)).await;
        if matches!(sent, Err(Lost::NoFrame(_))) {
            self.set(State::HostSilent);
        }
        sent
    }

    /// Runs one capability as a plugin. `input` is the call's input object.
    ///
    /// Output: `reply`, the value the plugin's host call resolves to, and `uncertain`, true
    /// only for an `act` that was sent and got no reply frame.
    pub async fn call(&self, plugin: &str, phase: Phase, capability: &str, input: &Value) -> Value {
        self.carry(plugin, phase, capability, input, None).await
    }

    /// One call the owner confirmed by an input this process took itself: mints the host's
    /// token for this session, capability and input, then makes the call with it in the act
    /// phase. Inputs: as [`Self::call`]. Output: as [`Self::call`]; a refused mint is the
    /// reply and no call is made.
    pub async fn confirmed_call(&self, plugin: &str, capability: &str, input: &Value) -> Value {
        let refused = |code: &str| json!({ "reply": failed(code), "uncertain": false });
        if !is_call(plugin, capability, input) {
            return refused("sdk_input_invalid");
        }
        let named = Value::from(capability).to_string();
        let text = Value::from(input.to_string()).to_string();
        let minted = self
            .on_session(plugin, Phase::Render, |id| {
                Zeroizing::new(format!(
                    r#"{{"op":"confirm","session":"{id}","capability":{named},"input":{text}}}"#
                ))
            })
            .await;
        let minted = match minted {
            Ok(minted) => minted,
            Err(lost) => return refused(lost.code()),
        };
        let token = minted["confirm"]
            .as_str()
            .filter(|token| token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()));
        let Some(token) = token else {
            return refused(code_of(&minted["refused"]).code());
        };
        let token = Zeroizing::new(token.to_owned());
        self.carry(plugin, Phase::Act, capability, input, Some(&token))
            .await
    }

    async fn carry(
        &self,
        plugin: &str,
        phase: Phase,
        capability: &str,
        input: &Value,
        confirm: Option<&str>,
    ) -> Value {
        let refused = |code: &str| json!({ "reply": failed(code), "uncertain": false });
        if !is_call(plugin, capability, input) {
            return refused("sdk_input_invalid");
        }
        if let (None, Phase::Act, Some(folder)) = (confirm, phase, owner::Folder::of(capability)) {
            return match folder {
                owner::Folder::Trash => self.ask_trash(plugin, input).await,
                owner::Folder::MoveProject | owner::Folder::CopyProject => {
                    self.ask_move(plugin, folder, input).await
                }
                _ => self.ask_folder(plugin, folder, capability, input),
            };
        }
        let text = input.to_string();
        let quoted = (
            Value::from(capability).to_string(),
            Value::from(text.as_str()).to_string(),
        );
        let token = confirm.map_or(String::new(), |token| format!(r#","confirm":"{token}""#));
        let token = Zeroizing::new(token);
        let Ok(slot) = self.slot(plugin) else {
            return refused("sdk_input_invalid");
        };
        let generation = slot.generation.load(Ordering::SeqCst);
        let used = Mutex::new(Zeroizing::new(String::new()));
        let answered = self
            .on_session(plugin, phase, |id| {
                *lock(&used) = Zeroizing::new(id.to_owned());
                Zeroizing::new(format!(
                    r#"{{"op":"call","session":"{id}","capability":{},"phase":"{}","input":{}{}}}"#,
                    quoted.0,
                    phase.word(),
                    quoted.1,
                    token.as_str()
                ))
            })
            .await;
        let ask = match (&answered, phase, confirm) {
            (Ok(value), Phase::Act, None) => {
                let sent = owner::Sent {
                    plugin: plugin.to_owned(),
                    slot,
                    generation,
                    session: std::mem::take(&mut *lock(&used)),
                };
                self.ask_of(sent, capability, &text, value).await
            }
            _ => None,
        };
        let mut answer = match answered {
            Ok(value) => answer_of_value(value),
            Err(lost) => answer_of_lost(phase, &lost),
        };
        if let Some(ask) = ask {
            answer["ask"] = ask;
        }
        answer
    }

    /// Takes a plugin's call for one of its pages. A plugin's pages are numbered in the order
    /// they open, so a newer page drops what an older one left, and an older page's late call
    /// is turned away. Inputs: the plugin and the page. Output: whether the page is current.
    pub async fn admit(&self, plugin: &str, page: u64) -> bool {
        let left = {
            let mut pages = lock(&self.pages);
            let latest = pages.entry(plugin.to_owned()).or_insert(page);
            if page < *latest {
                return false;
            }
            let newer = page > *latest;
            *latest = page;
            newer.then(|| self.retire(plugin)).flatten()
        };
        if let Some(slot) = left {
            self.end(slot).await;
        }
        true
    }

    /// Releases a plugin whose page is gone, unless a newer page has already called: a release
    /// that arrives late leaves that page's session and calls alone. Inputs: the plugin and
    /// the page that closed.
    pub async fn release(&self, plugin: &str, page: u64) {
        let left = {
            let mut pages = lock(&self.pages);
            if pages.get(plugin).is_some_and(|latest| *latest > page) {
                return;
            }
            pages.insert(plugin.to_owned(), page.saturating_add(1));
            self.retire(plugin)
        };
        if let Some(slot) = left {
            self.end(slot).await;
        }
    }

    /// Ends a plugin's calls that are still waiting to be sent, keeping its session.
    pub fn cancel(&self, plugin: &str) {
        if let Some(slot) = lock(&self.slots).get(plugin) {
            slot.generation.fetch_add(1, Ordering::SeqCst);
        }
        lock(&self.asks).forget(plugin);
    }

    /// Drops every page of a window that loaded anew, whose plugins number their pages from 0
    /// again, and ends what waits on them. Output: the slots, whose sessions
    /// [`Self::end_all`] closes.
    pub fn forget_pages(&self) -> Vec<Arc<Slot>> {
        let mut pages = lock(&self.pages);
        pages.clear();
        let held: Vec<String> = lock(&self.slots).keys().cloned().collect();
        held.iter().filter_map(|key| self.retire(key)).collect()
    }

    /// Closes the sessions of retired slots. Input: the slots.
    pub async fn end_all(&self, slots: Vec<Arc<Slot>>) {
        for slot in slots {
            self.end(slot).await;
        }
    }

    /// Takes a plugin's slot out of use and ends what waits on it. Output: the slot, whose
    /// session is still to be closed.
    fn retire(&self, plugin: &str) -> Option<Arc<Slot>> {
        lock(&self.asks).forget(plugin);
        let slot = lock(&self.slots).remove(plugin)?;
        slot.generation.fetch_add(1, Ordering::SeqCst);
        Some(slot)
    }

    /// Closes the session of a retired slot.
    async fn end(&self, slot: Arc<Slot>) {
        let id = slot.id.lock().await.take();
        if let Some(id) = id {
            self.send_close(&id).await;
        }
    }

    /// Ends a plugin's waiting calls and, with `release`, its session, whatever its page.
    pub async fn close(&self, plugin: &str, release: bool) {
        if !release {
            return self.cancel(plugin);
        }
        if let Some(slot) = self.retire(plugin) {
            self.end(slot).await;
        }
    }
}

#[cfg(all(test, unix))]
#[path = "session_tests.rs"]
pub(crate) mod tests;
