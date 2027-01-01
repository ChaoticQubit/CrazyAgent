mod address;
mod connections;
mod forward;
mod mask;
#[cfg(test)]
mod mask_tests;
mod place;
mod ports;
mod reply;
mod request;
mod servers;
#[cfg(all(test, unix))]
mod servers_tests;
mod written;

use address::{Upstream, confined, upstream};
use connections::{CONNECTIONS_MAX, Connections, Open};
use forward::Curl;
use kernel_common::relay_names::is_placeholder;
use kernel_processes::fd_wait::{self, Unwaited, Wake};
use kernel_security::relay_token::RelayToken;
use kernel_security::secret::SecretString;
use reply::{refuse, relay_reply, say};
use request::{Incoming, KeyHeader, authorized, read_body, read_head};
pub(super) use servers::{Behind, Guarded, ServerRelay};
use std::io::{BufRead, BufReader};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(all(test, unix))]
use address::TARGET_BYTES_MAX;
#[cfg(all(test, unix))]
use forward::{upstream_command, upstream_config};
#[cfg(all(test, unix))]
use ports::{closing_bound, first_bound};
#[cfg(all(test, unix))]
use request::{BODY_BYTES_MAX, HEADER_BYTES_MAX, HEADERS_MAX, LINE_BYTES_MAX};
#[cfg(all(test, unix))]
use std::io::{Read, Write};
#[cfg(all(test, unix))]
use std::net::SocketAddr;
#[cfg(all(test, unix))]
use std::path::{Path, PathBuf};

/// The refusal when the relay cannot start.
const UNAVAILABLE: &str = "agents_key_relay_unavailable";
/// How long one read or write on a harness connection may stall.
const CLIENT_TIME: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);
const WAIT_MAX: Duration = Duration::from_millis(250);

/// A relay's lock, taken whether or not a thread panicked holding it.
fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a harness is told when this system has no curl to reach its provider with.
const CURL_ABSENT: &str =
    "CrazyAgent needs curl and this computer doesn't have it, so install curl and try again.";

/// Why a caller is refused: a status alone, or one with words for the harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    Status(u16),
    Said(u16, &'static str),
}

impl From<u16> for Refused {
    fn from(status: u16) -> Self {
        Self::Status(status)
    }
}

/// A harness's connection, read and written without waiting inside the call.
type Harness = Unwaited<TcpStream>;

/// What one relay stands in front of.
trait Serves: Send + Sync {
    /// Answers the one request of a connection. Inputs: its reader, its writer and its
    /// slot. Output: Ok once the reply is relayed, or what the caller is refused with.
    fn answer(
        &self,
        reader: &mut BufReader<Harness>,
        caller: &mut Harness,
        slot: &Slot,
    ) -> Result<(), Refused>;
}

/// What every thread of one relay works from.
struct Shared {
    serves: Arc<dyn Serves>,
    connections: Connections,
    workers: Mutex<Vec<JoinHandle<()>>>,
    stop: AtomicBool,
}

impl Shared {
    fn open(&self) -> MutexGuard<'_, Vec<Open>> {
        self.connections.lock()
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

/// The listener of one relay on a port of this computer, with the threads that answer its
/// callers. Dropping it kills the requests still in flight and joins every thread.
struct Door {
    port: u16,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
    wake: Wake,
}

impl Door {
    /// Opens a relay. Inputs: what it stands in front of and the most connections it holds
    /// at once. Output: it, or the refusal of the listener.
    fn open(serves: Arc<dyn Serves>, most: usize) -> Result<Self, &'static str> {
        forward::supported().ok_or(UNAVAILABLE)?;
        let (listener, port) = ports::listening().map_err(|_| UNAVAILABLE)?;
        assert_ne!(port, 0);
        let shared = Arc::new(Shared {
            serves,
            connections: Connections::of(most),
            workers: Mutex::default(),
            stop: AtomicBool::new(false),
        });
        let (wake, woken) = fd_wait::wake_pair().map_err(|_| UNAVAILABLE)?;
        let theirs = Arc::clone(&shared);
        let accept = std::thread::Builder::new()
            .name("key-relay".into())
            .spawn(move || Doorway::new(&theirs).watch(&listener, &woken))
            .map_err(|_| UNAVAILABLE)?;
        Ok(Self {
            port,
            shared,
            accept: Some(accept),
            wake,
        })
    }
}

/// A model provider behind a relay.
struct Model {
    upstream: Upstream,
    key: Arc<SecretString>,
    token: RelayToken,
}

/// A host-owned model key relay on 127.0.0.1 for one agent launch. The agent's harness
/// gets the relay's address and a random placeholder token instead of the provider key;
/// the relay checks the token, swaps in the real key from host memory and forwards the
/// request to the provider through the system curl, streaming the reply back. The key
/// never reaches the agent's environment, arguments or files. Dropping the relay stops it:
/// provider requests still in flight are killed and their threads joined before it returns.
pub(super) struct Relay {
    door: Door,
    model: Arc<Model>,
}

impl Relay {
    /// Starts a relay for one provider base URL and key. Inputs: the base URL (https, or
    /// http to loopback) and the key, kept only in memory. Output: the running relay, or
    /// the refusal of the address or of the listener.
    pub(super) fn start(base_url: &str, key: Arc<SecretString>) -> Result<Self, &'static str> {
        let upstream = upstream(base_url)?;
        let token = RelayToken::mint().map_err(|_| UNAVAILABLE)?;
        assert!(is_placeholder(token.as_str()));
        let model = Arc::new(Model {
            upstream,
            key,
            token,
        });
        let door = Door::open(Arc::clone(&model) as Arc<dyn Serves>, CONNECTIONS_MAX)?;
        Ok(Self { door, model })
    }

    /// The placeholder the harness sends as its key: `crazyagent-relay-<64 hex>`.
    pub(super) fn token(&self) -> &str {
        self.model.token.as_str()
    }

    #[cfg(test)]
    fn port(&self) -> u16 {
        self.door.port
    }

    /// The base URL the harness uses instead of the provider's:
    /// `http://127.0.0.1:<port>` followed by the provider's base path.
    pub(super) fn base_url(&self) -> String {
        let Self { door, model } = self;
        format!("http://127.0.0.1:{}{}", door.port, model.upstream.path)
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.wake.rouse();
        self.accept.take().map(JoinHandle::join);
        self.shared.connections.cut_all();
        let finishing: Vec<_> = held(&self.shared.workers).drain(..).collect();
        finishing.into_iter().for_each(|worker| {
            let _ = worker.join();
        });
        assert!(self.shared.open().is_empty());
    }
}

/// Gives a connection's slot back when its request thread ends, however it ends.
struct Slot {
    shared: Arc<Shared>,
    id: u64,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.shared.connections.release(self.id);
    }
}

/// The accept side of a relay: what its threads share and the number of the last caller.
struct Doorway<'a> {
    shared: &'a Arc<Shared>,
    numbered: u64,
}

impl<'a> Doorway<'a> {
    fn new(shared: &'a Arc<Shared>) -> Self {
        Self {
            shared,
            numbered: 0,
        }
    }

    /// Accepts callers until the relay stops. With none waiting it waits for one or the
    /// wake, for at most `WAIT_MAX`; after a failed accept it sleeps `POLL`, since a
    /// listener whose caller cannot be accepted stays ready.
    fn watch(mut self, listener: &TcpListener, woken: &Wake) {
        while !self.shared.stopping() {
            let failed = match kernel_processes::spawn_gate::accept_tcp_std(listener) {
                Ok((stream, peer)) => {
                    if peer.ip().is_loopback() {
                        self.admit(stream);
                    }
                    continue;
                }
                Err(error) => error.kind(),
            };
            if failed == std::io::ErrorKind::WouldBlock {
                let clients = [listener];
                fd_wait::wait_for_clients(&clients, woken, Instant::now() + WAIT_MAX, POLL);
            } else {
                std::thread::sleep(POLL);
            }
        }
    }

    /// Gives one caller a slot and a request thread, or turns it away with 503.
    fn admit(&mut self, mut stream: TcpStream) {
        if stream.set_nonblocking(false).is_err() {
            return;
        }
        for limit in [TcpStream::set_read_timeout, TcpStream::set_write_timeout] {
            let _ = limit(&stream, Some(CLIENT_TIME));
        }
        let Ok(handle) = stream.try_clone() else {
            return;
        };
        self.numbered += 1;
        let id = self.numbered;
        if !self.shared.connections.admit(id, handle) {
            let _ = refuse(&mut stream, 503);
            return;
        }
        let slot = Slot {
            shared: Arc::clone(self.shared),
            id,
        };
        let spawned = std::thread::Builder::new()
            .name("key-relay-request".into())
            .spawn(move || serve(stream, &slot));
        if let Ok(worker) = spawned {
            let mut workers = held(&self.shared.workers);
            workers.retain(|worker| !worker.is_finished());
            workers.push(worker);
        }
    }
}

/// Answers the one request of a connection and closes it.
fn serve(caller: TcpStream, slot: &Slot) {
    let reading = caller
        .try_clone()
        .and_then(|reading| Unwaited::new(reading, CLIENT_TIME));
    let Ok(mut caller) = Unwaited::new(caller, CLIENT_TIME) else {
        return;
    };
    let outcome = match reading {
        Ok(reading) => {
            let serves = Arc::clone(&slot.shared.serves);
            serves.answer(&mut BufReader::new(reading), &mut caller, slot)
        }
        Err(_) => Err(500.into()),
    };
    outcome.unwrap_or_else(|refused| {
        let _ = match refused {
            Refused::Status(status) => refuse(&mut caller, status),
            Refused::Said(status, words) => say(&mut caller, status, words),
        };
    });
    let _ = caller.socket().shutdown(Shutdown::Both);
}

impl Serves for Model {
    fn answer(
        &self,
        reader: &mut BufReader<Harness>,
        caller: &mut Harness,
        slot: &Slot,
    ) -> Result<(), Refused> {
        let Slot { shared, id } = slot;
        let (request, form) = checked(reader, self, &shared.connections, *id)?;
        let curl = Curl::start(self, &request, form)?;
        curl.relay(shared, *id, &request.body, |output| {
            relay_reply(&mut BufReader::new(output), caller).map_err(Refused::from)
        })
    }
}

/// Reads one request, the token before anything else is looked at or read.
/// Output: the whole request and the header its token came in, or a refusal status.
fn checked(
    reader: &mut impl BufRead,
    model: &Model,
    connections: &Connections,
    id: u64,
) -> Result<(Incoming, KeyHeader), u16> {
    let mut request = read_head(reader)?;
    let Some(form) = authorized(&request, &model.token) else {
        return Err(401);
    };
    connections.authorize(id);
    confined(&request.target, &model.upstream)?;
    read_body(reader, &request.headers).map(|body| {
        request.body = body;
        (request, form)
    })
}

#[cfg(all(test, unix))]
mod tests;
