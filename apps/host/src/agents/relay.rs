mod address;
mod connections;
mod forward;
mod ports;
mod reply;
mod request;

use address::{Upstream, confined, upstream};
use connections::{Connections, Open};
use forward::Curl;
use kernel_common::relay_names::is_placeholder;
use kernel_processes::fd_wait::{self, Wake};
use kernel_security::relay_token::RelayToken;
use kernel_security::secret::SecretString;
use reply::refuse;
use request::{authorized, read_body, read_head};
use std::io::{BufRead, BufReader};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(test)]
use address::TARGET_BYTES_MAX;
#[cfg(test)]
use connections::CONNECTIONS_MAX;
#[cfg(test)]
use forward::{CURL, upstream_command, upstream_config};
#[cfg(test)]
use ports::{closing_bound, first_bound};
#[cfg(test)]
use reply::relay_reply;
#[cfg(test)]
use request::{BODY_BYTES_MAX, HEADER_BYTES_MAX, HEADERS_MAX, Incoming, KeyHeader, LINE_BYTES_MAX};
#[cfg(test)]
use std::io::{Read, Write};
#[cfg(test)]
use std::net::SocketAddr;
#[cfg(test)]
use std::path::{Path, PathBuf};

/// The refusal when the relay cannot start.
const UNAVAILABLE: &str = "agents_key_relay_unavailable";
/// How long one read or write on a harness connection may stall.
const CLIENT_TIME: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);
const WAIT_MAX: Duration = Duration::from_millis(250);

/// What every thread of one relay works from.
struct Shared {
    upstream: Upstream,
    key: Arc<SecretString>,
    token: RelayToken,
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

    fn workers(&self) -> MutexGuard<'_, Vec<JoinHandle<()>>> {
        self.workers.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A host-owned model key relay on 127.0.0.1 for one agent launch. The agent's harness
/// gets the relay's address and a random placeholder token instead of the provider key;
/// the relay checks the token, swaps in the real key from host memory and forwards the
/// request to the provider through the system curl, streaming the reply back. The key
/// never reaches the agent's environment, arguments or files. Dropping the relay stops it:
/// provider requests still in flight are killed and their threads joined before it returns.
pub(super) struct Relay {
    port: u16,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
    wake: Wake,
}

impl Relay {
    /// Starts a relay for one provider base URL and key. Inputs: the base URL (https, or
    /// http to loopback) and the key, kept only in memory. Output: the running relay, or
    /// the refusal of the address or of the listener.
    pub(super) fn start(base_url: &str, key: Arc<SecretString>) -> Result<Self, &'static str> {
        let upstream = upstream(base_url)?;
        forward::supported().ok_or(UNAVAILABLE)?;
        let token = RelayToken::mint().map_err(|_| UNAVAILABLE)?;
        assert!(is_placeholder(token.as_str()));
        let (listener, port) = ports::listening().map_err(|_| UNAVAILABLE)?;
        assert_ne!(port, 0);
        let shared = Arc::new(Shared {
            upstream,
            key,
            token,
            connections: Connections::default(),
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

    /// The placeholder the harness sends as its key: `crazyagent-relay-<64 hex>`.
    pub(super) fn token(&self) -> &str {
        self.shared.token.as_str()
    }

    #[cfg(test)]
    fn port(&self) -> u16 {
        self.port
    }

    /// The base URL the harness uses instead of the provider's:
    /// `http://127.0.0.1:<port>` followed by the provider's base path.
    pub(super) fn base_url(&self) -> String {
        let Self { port, shared, .. } = self;
        format!("http://127.0.0.1:{port}{}", shared.upstream.path)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.wake.rouse();
        self.accept.take().map(JoinHandle::join);
        self.shared.connections.cut_all();
        let finishing: Vec<_> = self.shared.workers().drain(..).collect();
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
        use std::io::ErrorKind::WouldBlock;
        while !self.shared.stopping() {
            match kernel_processes::spawn_gate::accept_tcp_std(listener) {
                Ok((stream, peer)) if peer.ip().is_loopback() => self.admit(stream),
                Ok(_) => {}
                Err(error) if error.kind() == WouldBlock => {
                    let deadline = Instant::now() + WAIT_MAX;
                    fd_wait::wait_for_clients(&[listener], woken, deadline, POLL);
                }
                Err(_) => std::thread::sleep(POLL),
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
            let mut workers = self.shared.workers();
            workers.retain(|worker| !worker.is_finished());
            workers.push(worker);
        }
    }
}

/// Answers the one request of a connection and closes it.
fn serve(mut stream: TcpStream, slot: &Slot) {
    let outcome = stream
        .try_clone()
        .map_err(|_| 500)
        .and_then(|reading| exchange(&mut BufReader::new(reading), &mut stream, slot));
    if let Err(status) = outcome {
        let _ = refuse(&mut stream, status);
    }
    let _ = stream.shutdown(Shutdown::Both);
}

/// Checks a request, the token before anything else is looked at or read, and forwards it.
/// Output: Ok once the reply is relayed, or the status the harness is refused with.
fn exchange(reader: &mut impl BufRead, stream: &mut TcpStream, slot: &Slot) -> Result<(), u16> {
    let Slot { shared, id } = slot;
    let mut incoming = read_head(reader)?;
    let scheme = authorized(&incoming, &shared.token).ok_or(401_u16)?;
    shared.connections.authorize(*id);
    confined(&incoming.target, &shared.upstream)?;
    incoming.body = read_body(reader, &incoming.headers)?;
    Curl::start(shared, &incoming, scheme)?.relay(shared, *id, &incoming.body, stream)
}

#[cfg(all(test, unix))]
mod tests;
