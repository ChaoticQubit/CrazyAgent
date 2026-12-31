use super::dispatch::{Dispatch, Phase, Picking};
use crate::owner_auth::packet::owner_packet_buffer;
use crate::owner_auth::{Admitted, OwnerError, OwnerKeys};
use crate::session::{self, SessionStore, hex_into, secret_from_hex, secret_hex};
use bus_gateway::CONFIRM_REFUSED;
use bus_gateway::endpoint::Wiping;
use bus_gateway::listener::WIRE_VERSION;
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use kernel_plugin_host::permission::Tier;
use kernel_processes::version::{VERSION, commit};
use kernel_security::secret::{SECRET_BYTES_MAX, SecretString};
use kernel_security::secrets::OwnerEntry;
use sdk::Refusal;
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[cfg(all(test, unix))]
mod tests;

/// The bytes of the length a request frame starts with.
const LENGTH_BYTES: usize = 4;

/// The refusal of a hello that does not admit its client: one code for a wrong packet, a
/// wrong capability, a replaced socket and a capability file that changed.
pub const HELLO_REFUSED: &str = "hello_refused";

/// The refusal of a pick from a session whose plugin may not change what it is for.
pub const PICK_REFUSED: &str = "pick_refused";

/// The refusal of a paste whose plugin or key cannot be taken.
pub const PASTE_REFUSED: &str = "paste_refused";

/// Whether the host's endpoint is still the one it bound. Output: the answer, or the refusal
/// of the check itself.
pub type SocketCheck = Box<dyn Fn() -> Result<bool, OwnerError> + Send + Sync>;

/// One owner client the host admits: its kind, 0 for the terminal and 1 for the desktop app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostOwner {
    kind: u8,
}

impl HostOwner {
    /// The owner of a client kind. Input: the kind. Output: the owner.
    pub fn of(kind: u8) -> Self {
        Self { kind }
    }
}

impl Admitted for HostOwner {
    fn same_owner(&self, other: &Self) -> bool {
        self.kind == other.kind
    }

    fn epoch(&self) -> i64 {
        0
    }
}

/// How long a `stop` may wait to be decided. A client waits five seconds for the answer, so a
/// stop decided later has nobody left to hear of it.
const STOP_WAIT: Duration = Duration::from_secs(4);

/// The refusal of a hello whose wire version is missing or is not the host's.
pub const WIRE_REFUSED: &str = "wire_version";

/// The bundled UI plugin of an id: only a tier-3 plugin may open a client session. Input: the
/// id. Output: the plugin, or none.
pub fn bundled(id: &str) -> Option<&'static str> {
    BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.tier == Tier::T3)
        .map(|grant| grant.plugin)
        .find(|plugin| *plugin == id)
}

/// The first look at a request body: its op and its wire version, with every other field
/// ignored, so a hello of a newer wire with more fields still reads as a hello.
#[derive(Deserialize)]
struct Lenient {
    op: String,
    #[serde(default)]
    wire: Option<serde_json::Value>,
}

/// One request of a client, one JSON object per connection. `hello` presents the owner packet
/// in hex and the wire version and names the plugin the session is for; `open` trades the
/// token for a session id; `after` polls one stem's events after a seq; `close` ends a
/// session; `call` runs one capability as the session's plugin in the phase of the export
/// that made it, spending the owner's token when it carries one; `confirm` mints that token
/// for one capability and input, after the owner's click; `paste` runs an `act` call with the
/// key the owner typed, for the plugin that asked and the hosts the owner was shown; `pick`
/// acts on a folder or name the owner chose; `terminal` is the owner's own use of a
/// terminal, which no capability reaches; `editor` is the owner's own use of a project's
/// editor, whose address and token file no capability and no plugin is given. `version`
/// answers the host's version, build, process id and running work with no session, and
/// `stop` ends the host for the owner, so an app can
/// replace a host of another build.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request<'a> {
    Hello {
        wire: u32,
        packet: &'a str,
        plugin: &'a str,
    },
    Open {
        token: &'a str,
    },
    After {
        session: &'a str,
        stem: &'a str,
        #[serde(borrow)]
        kinds: Vec<&'a str>,
        after: u64,
    },
    Close {
        session: &'a str,
    },
    Call {
        session: &'a str,
        capability: &'a str,
        phase: Phase,
        input: String,
        #[serde(default)]
        confirm: Option<&'a str>,
    },
    Version {},
    Stop {
        packet: &'a str,
        agents: bool,
    },
    Confirm {
        session: &'a str,
        capability: &'a str,
        input: String,
    },
    Paste {
        session: &'a str,
        capability: &'a str,
        input: String,
        plugin: &'a str,
        hosts: Vec<String>,
        secret: &'a str,
    },
    Pick {
        session: &'a str,
        picking: Picking,
        value: String,
    },
    Terminal {
        session: &'a str,
        action: serde_json::Value,
    },
    Editor {
        session: &'a str,
        action: serde_json::Value,
    },
}

/// One event of a poll's reply.
#[derive(Serialize)]
struct Event {
    seq: u64,
    kind: String,
    at_ms: u64,
    body_hex: String,
}

/// The reply of a poll: the events, the seq to poll after next and whether events were left
/// out of this page.
#[derive(Serialize)]
struct Polled {
    events: Vec<Event>,
    next: u64,
    more: bool,
}

/// What the host answers a client: the sessions it holds, the owner capabilities that admit
/// a hello and the check that its endpoint is still its own.
pub struct Requests {
    sessions: SessionStore,
    owners: OwnerKeys<HostOwner>,
    socket: SocketCheck,
    dispatch: Dispatch,
    started: Instant,
    on_stop: Option<Box<dyn Fn() + Send + Sync>>,
    stop_wait: Duration,
    /// Whether a stop is decided and ends the host's work, or has.
    stopping: AtomicBool,
}

impl Requests {
    /// The answerer over a session store and the owner keys. Inputs: the sessions, the keys,
    /// the socket check and the dispatcher of calls. Output: the answerer, whose clock starts
    /// now.
    pub fn new(
        sessions: SessionStore,
        owners: OwnerKeys<HostOwner>,
        socket: SocketCheck,
        dispatch: Dispatch,
    ) -> Self {
        Self {
            sessions,
            owners,
            socket,
            dispatch,
            started: Instant::now(),
            on_stop: None,
            stop_wait: STOP_WAIT,
            stopping: AtomicBool::new(false),
        }
    }

    /// Lets `stop` end the host by calling `end`. Without it `stop` is refused.
    pub(crate) fn stopping_with(self, end: Box<dyn Fn() + Send + Sync>) -> Self {
        Self {
            on_stop: Some(end),
            ..self
        }
    }

    /// The milliseconds since this answerer started. Output: the time.
    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// [`Requests::answer_from`] for a client whose process is not known.
    #[cfg(all(test, unix))]
    fn answer(&self, frame: Vec<u8>) -> Vec<u8> {
        self.answer_from(frame, None)
    }

    /// Deletes the copies of folders left without a record.
    pub(super) fn sweep_folders(&self) {
        self.dispatch.sweep_folders();
    }

    /// Answers one request frame and wipes it, since it may carry a capability or a token.
    /// Inputs: the frame, its big-endian length first, which the reader already bounded, and
    /// the client's process id as the transport gives it, or none.
    /// Output: the JSON reply, a refusal with a fixed code for a request that parsed and
    /// failed, and no bytes for one that did not parse.
    ///
    /// # Panics
    ///
    /// When the frame holds no body after its length.
    pub fn answer_from(&self, mut frame: Vec<u8>, process: Option<u32>) -> Vec<u8> {
        self.answer_with(&mut frame, |body| self.reply(body, process))
    }

    /// Serves a frame with the given server and wipes the frame whether the server returns or
    /// panics. Inputs: the frame and the server of its body. Output: the server's reply.
    ///
    /// # Panics
    ///
    /// When the frame holds no body after its length, or the server panics.
    fn answer_with(&self, frame: &mut Vec<u8>, serve: impl FnOnce(&[u8]) -> Vec<u8>) -> Vec<u8> {
        let mut guard = Wiping::new(frame);
        assert!(
            guard.buffer().len() > LENGTH_BYTES,
            "a served frame carries a body after its length"
        );
        serve(&guard.buffer()[LENGTH_BYTES..])
    }

    /// The answer to a body the strict parse refused: a hello whose wire is missing or is not
    /// the host's is told so, whatever else it carries, and any other body gets no bytes.
    /// Input: the body. Output: the reply.
    fn unparsed(body: &[u8]) -> Vec<u8> {
        match serde_json::from_slice::<Lenient>(body) {
            Ok(first)
                if first.op == "hello"
                    && first.wire != Some(serde_json::Value::from(WIRE_VERSION)) =>
            {
                refused(WIRE_REFUSED)
            }
            _ => Vec::new(),
        }
    }

    /// Parses and serves one request body. Input: the body. Output: the reply.
    fn reply(&self, body: &[u8], process: Option<u32>) -> Vec<u8> {
        let request = match serde_json::from_slice::<Request<'_>>(body) {
            Ok(request) => request,
            Err(_) => return Self::unparsed(body),
        };
        let now = self.now_ms();
        match request {
            Request::Version {} => {
                let work = self.dispatch.running_work();
                serde_json::json!({
                    "version": VERSION,
                    "build": commit(),
                    "pid": std::process::id(),
                    "agents": work.total(),
                    "work": work.kinds,
                    "uncounted": work.uncounted,
                })
                .to_string()
                .into_bytes()
            }
            Request::Stop { packet, agents } => self.stop(packet, agents),
            Request::Hello {
                wire,
                packet,
                plugin,
            } => match wire == WIRE_VERSION {
                true => self.hello(packet, plugin, now),
                false => refused(WIRE_REFUSED),
            },
            Request::Open { token } => {
                let Some(token) = secret_from_hex(token.as_bytes()) else {
                    return refused(session::TOKEN_REFUSED);
                };
                match self.sessions.open_by(&token, now, process) {
                    Ok(id) => secret_reply("session", &id),
                    Err(code) => refused(code),
                }
            }
            Request::After {
                session,
                stem,
                kinds,
                after,
            } => {
                let Some(id) = secret_from_hex(session.as_bytes()) else {
                    return refused(session::SESSION_UNKNOWN);
                };
                match self.sessions.after(&id, stem, &kinds, after, now) {
                    Ok(page) => polled(page),
                    Err(code) => refused(code),
                }
            }
            Request::Close { session } => {
                let Some(id) = secret_from_hex(session.as_bytes()) else {
                    return refused(session::SESSION_UNKNOWN);
                };
                let closed = self.sessions.close(&id);
                self.dispatch.drop_copies(&self.sessions.left());
                format!(r#"{{"closed":{closed}}}"#).into_bytes()
            }
            Request::Call {
                session,
                capability,
                phase,
                input,
                confirm,
            } => {
                let Some(id) = secret_from_hex(session.as_bytes()) else {
                    return refused(session::SESSION_UNKNOWN);
                };
                let Some(plugin) = self.sessions.touch(&id, now) else {
                    return refused(session::SESSION_UNKNOWN);
                };
                let confirmed = match confirm {
                    None => None,
                    Some(text) => {
                        let spent = secret_from_hex(text.as_bytes())
                            .ok_or(CONFIRM_REFUSED)
                            .and_then(|token| {
                                self.sessions
                                    .spend(&id, &token, capability, input.as_bytes(), now)
                            });
                        match spent {
                            Ok(confirmed) => Some(confirmed),
                            Err(code) => return refused(code),
                        }
                    }
                };
                self.dispatch
                    .call(plugin, phase, capability, input.as_bytes(), confirmed)
            }
            Request::Paste {
                session,
                capability,
                input,
                plugin: asker,
                hosts,
                secret,
            } => {
                let Some(id) = secret_from_hex(session.as_bytes()) else {
                    return refused(session::SESSION_UNKNOWN);
                };
                let Some(plugin) = self.sessions.touch(&id, now) else {
                    return refused(session::SESSION_UNKNOWN);
                };
                let Some(entry) = owner_entry(asker, hosts, secret) else {
                    return refused(PASTE_REFUSED);
                };
                eprintln!("host_key_pasted plugin={}", entry.plugin);
                self.dispatch
                    .paste(plugin, capability, input.as_bytes(), entry)
            }
            Request::Pick {
                session,
                picking,
                value,
            } => {
                let Some(id) = secret_from_hex(session.as_bytes()) else {
                    return refused(session::SESSION_UNKNOWN);
                };
                let Some(plugin) = self.sessions.touch(&id, now) else {
                    return refused(session::SESSION_UNKNOWN);
                };
                let needs = picking.needs(&value);
                let may = BUNDLED_GRANTS.iter().any(|grant| {
                    grant.plugin == plugin
                        && needs.is_some_and(|needs| grant.permissions.contains(&needs))
                });
                if !may {
                    return refused(PICK_REFUSED);
                }
                eprintln!("host_owner_pick plugin={plugin} picking={picking:?}");
                let answer = self.dispatch.pick(picking, &value);
                if let Some(copy) = picking.notes_copy(&value, &answer) {
                    self.sessions.pick(&id, copy);
                }
                self.dispatch.drop_copies(&self.sessions.left());
                answer
            }
            Request::Terminal { session, action } => {
                let Some(id) = secret_from_hex(session.as_bytes()) else {
                    return refused(session::SESSION_UNKNOWN);
                };
                if self.sessions.touch(&id, now).is_none() {
                    return refused(session::SESSION_UNKNOWN);
                }
                self.dispatch.terminal(action)
            }
            Request::Editor { session, action } => {
                let Some(id) = secret_from_hex(session.as_bytes()) else {
                    return refused(session::SESSION_UNKNOWN);
                };
                if self.sessions.touch(&id, now).is_none() {
                    return refused(session::SESSION_UNKNOWN);
                }
                self.dispatch.editor(action)
            }
            Request::Confirm {
                session,
                capability,
                input,
            } => {
                let Some(id) = secret_from_hex(session.as_bytes()) else {
                    return refused(session::SESSION_UNKNOWN);
                };
                match self
                    .sessions
                    .confirm(&id, capability, input.as_bytes(), now)
                {
                    Ok((token, client)) => {
                        eprintln!("host_confirm_minted client={client}");
                        secret_reply("confirm", &token)
                    }
                    Err(code) => refused(code),
                }
            }
        }
    }

    /// Ends the host for an app of another build: it takes the owner packet, and stops running
    /// work only when `agents` says the owner agreed. A stop that cannot be decided while its
    /// client waits ends nothing, and one asked for while another ends the work is told that
    /// the host stops.
    fn stop(&self, packet: &str, agents: bool) -> Vec<u8> {
        let asked = Instant::now();
        let mut bytes = owner_packet_buffer();
        if !hex_into(packet.as_bytes(), &mut **bytes)
            || self
                .owners
                .authenticate(&bytes, || (self.socket)())
                .is_err()
        {
            return refused(HELLO_REFUSED);
        }
        let Some(end) = &self.on_stop else {
            return refused("host_stop_unserved");
        };
        const STOPPING: &[u8] = br#"{"stopping":true}"#;
        if self.stopping.load(Ordering::SeqCst) {
            return STOPPING.to_vec();
        }
        let decided = Cell::new(false);
        let wanted = || {
            decided.set(asked.elapsed() < self.stop_wait);
            if decided.get() {
                self.stopping.store(true, Ordering::SeqCst);
            }
            decided.get()
        };
        let closed = self.dispatch.close_work(agents, &wanted);
        if closed.is_err() && decided.get() {
            self.stopping.store(false, Ordering::SeqCst);
        }
        match closed {
            Ok(()) => {
                end();
                STOPPING.to_vec()
            }
            Err(Refusal::Failed { code } | Refusal::Rejected { code }) => refused(&code),
            Err(_) => refused("agents_running"),
        }
    }

    /// Admits an owner client by its packet and mints a token for a session of one plugin.
    /// Inputs: the packet in hex, the plugin id and the time. Output: the token, or a refusal
    /// whose code says nothing about why the packet failed.
    fn hello(&self, packet: &str, plugin: &str, now: u64) -> Vec<u8> {
        let mut bytes = owner_packet_buffer();
        if !hex_into(packet.as_bytes(), &mut **bytes) {
            return refused(HELLO_REFUSED);
        }
        let Ok(owner) = self.owners.authenticate(&bytes, || (self.socket)()) else {
            return refused(HELLO_REFUSED);
        };
        match self.sessions.mint(plugin, owner.kind, now) {
            Ok(token) => secret_reply("token", &token),
            Err(code) => refused(code),
        }
    }
}

/// The permission a plugin holds to be given a key.
const KEEPS_KEYS: &str = "secrets.put";

/// The owner's paste as the kernel takes it. Inputs: the plugin that asked, the hosts the
/// owner was shown and the key in hex. Output: the paste, or none for a plugin that may keep
/// no key, a text that is no hex or a key that is empty or too long.
fn owner_entry(plugin: &str, hosts: Vec<String>, secret: &str) -> Option<OwnerEntry> {
    let plugin = BUNDLED_GRANTS
        .iter()
        .find(|grant| grant.plugin == plugin && grant.permissions.contains(&KEEPS_KEYS))?
        .plugin;
    let length = secret.len() / 2;
    if length == 0 || length > SECRET_BYTES_MAX || secret.len() != length * 2 {
        return None;
    }
    let mut value = vec![0; length];
    let whole = hex_into(secret.as_bytes(), &mut value);
    let value = SecretString::new(value).ok()?;
    whole.then_some(OwnerEntry {
        plugin,
        hosts,
        value,
    })
}

/// A refusal reply. Input: the fixed code. Output: the JSON.
pub(super) fn refused(code: &str) -> Vec<u8> {
    format!(r#"{{"refused":"{code}"}}"#).into_bytes()
}

/// A reply that carries one secret, built so the hex text of the secret is wiped after it is
/// copied in. Inputs: the key and the secret. Output: the JSON.
fn secret_reply(key: &str, secret: &session::Secret) -> Vec<u8> {
    let text = secret_hex(secret);
    let mut reply = Vec::with_capacity(key.len() + text.len() + 8);
    reply.extend_from_slice(format!(r#"{{"{key}":""#).as_bytes());
    reply.extend_from_slice(&text);
    reply.extend_from_slice(br#""}"#);
    reply
}

/// The lower-case hex text of bytes. Input: the bytes. Output: the text.
fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 15)]));
    }
    text
}

/// The reply of a poll. Input: the page. Output: the JSON.
fn polled(page: kernel_storage::state_log::page::Page) -> Vec<u8> {
    let reply = Polled {
        events: page
            .events
            .into_iter()
            .map(|event| Event {
                seq: event.seq,
                kind: event.kind,
                at_ms: event.at_ms,
                body_hex: hex(&event.body),
            })
            .collect(),
        next: page.next,
        more: page.more,
    };
    serde_json::to_vec(&reply).unwrap_or_else(|_| refused(session::STORE_FAILED))
}
