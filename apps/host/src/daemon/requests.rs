use crate::owner_auth::packet::owner_packet_buffer;
use crate::owner_auth::{Admitted, OwnerError, OwnerKeys};
use crate::session::{self, SessionStore, hex_into, secret_from_hex, secret_hex};
use bus_gateway::endpoint::Wiping;
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use serde::{Deserialize, Serialize};
use std::time::Instant;

#[cfg(all(test, unix))]
mod tests;

/// The bytes of the length a request frame starts with.
const LENGTH_BYTES: usize = 4;

/// The refusal of a hello that does not admit its client: one code for a wrong packet, a
/// wrong capability, a replaced socket and a capability file that changed.
pub const HELLO_REFUSED: &str = "hello_refused";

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

/// The bundled plugin of an id. Input: the id. Output: the plugin, or none.
pub fn bundled(id: &str) -> Option<&'static str> {
    BUNDLED_GRANTS
        .iter()
        .map(|grant| grant.plugin)
        .find(|plugin| *plugin == id)
}

/// One request of a client, one JSON object per connection. `hello` presents the owner packet
/// in hex and names the plugin the session is for; `open` trades the token for a session id;
/// `after` polls one stem's events after a seq; `close` ends a session.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request<'a> {
    Hello {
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
    started: Instant,
}

impl Requests {
    /// The answerer over a session store and the owner keys. Inputs: the sessions, the keys
    /// and the socket check. Output: the answerer, whose clock starts now.
    pub fn new(sessions: SessionStore, owners: OwnerKeys<HostOwner>, socket: SocketCheck) -> Self {
        Self {
            sessions,
            owners,
            socket,
            started: Instant::now(),
        }
    }

    /// The milliseconds since this answerer started. Output: the time.
    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Answers one request frame and wipes it, since it may carry a capability or a token.
    /// Input: the frame, its big-endian length first, which the reader already bounded.
    /// Output: the JSON reply, a refusal with a fixed code for a request that parsed and
    /// failed, and no bytes for one that did not parse.
    ///
    /// # Panics
    ///
    /// When the frame holds no body after its length.
    pub fn answer(&self, mut frame: Vec<u8>) -> Vec<u8> {
        self.answer_with(&mut frame, |body| self.reply(body))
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

    /// Parses and serves one request body. Input: the body. Output: the reply.
    fn reply(&self, body: &[u8]) -> Vec<u8> {
        let Ok(request) = serde_json::from_slice::<Request<'_>>(body) else {
            return Vec::new();
        };
        let now = self.now_ms();
        match request {
            Request::Hello { packet, plugin } => self.hello(packet, plugin, now),
            Request::Open { token } => {
                let Some(token) = secret_from_hex(token.as_bytes()) else {
                    return refused(session::TOKEN_REFUSED);
                };
                match self.sessions.open(&token, now) {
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
                format!(r#"{{"closed":{}}}"#, self.sessions.close(&id)).into_bytes()
            }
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
        if self
            .owners
            .authenticate(&bytes, || (self.socket)())
            .is_err()
        {
            return refused(HELLO_REFUSED);
        }
        match self.sessions.mint(plugin, now) {
            Ok(token) => secret_reply("token", &token),
            Err(code) => refused(code),
        }
    }
}

/// A refusal reply. Input: the fixed code. Output: the JSON.
fn refused(code: &str) -> Vec<u8> {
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
