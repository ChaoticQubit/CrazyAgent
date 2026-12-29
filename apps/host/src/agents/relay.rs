use kernel_common::relay_names::is_placeholder;
use kernel_processes::fd_wait::{self, Wake};
use kernel_security::relay_token::RelayToken;
use kernel_security::secret::Piece::{Escaped, Plain};
use kernel_security::secret::SecretString;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The refusal when the relay cannot start.
const UNAVAILABLE: &str = "agents_key_relay_unavailable";
/// The refusal of an address no key may be sent to.
const UPSTREAM_REFUSED: &str = "agents_endpoint_refused";
/// The refusal of a request that does not fit a curl config.
const REQUEST_REFUSED: &str = "agents_key_relay_request";
const CURL: &str = "/usr/bin/curl";
/// How long a port is asked whether something listens on it.
const LISTENED_WAIT: Duration = Duration::from_millis(200);
const CONNECTIONS_MAX: usize = 16;
const LINE_BYTES_MAX: u64 = 16 * 1024;
const HEADER_BYTES_MAX: usize = 64 * 1024;
const HEADERS_MAX: usize = 100;
const BODY_BYTES_MAX: usize = 64 << 20;
const RESPONSE_BYTES_MAX: u64 = 512 << 20;
const DECODE_ROUNDS_MAX: usize = 4;
const TARGET_BYTES_MAX: usize = 8 * 1024;
const CLIENT_TIME: Duration = Duration::from_secs(60);
const UPSTREAM_CONNECT_SECS: &str = "15";
const UPSTREAM_TIME_SECS: &str = "1800";
const POLL: Duration = Duration::from_millis(50);
const WAIT_MAX: Duration = Duration::from_millis(250);
const REQUEST_DROPPED: [&str; 15] = [
    "host",
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authorization",
    "transfer-encoding",
    "content-length",
    "expect",
    "te",
    "trailer",
    "upgrade",
    "accept-encoding",
    "x-api-key",
    "authorization",
    "x-goog-api-key",
];
const RESPONSE_DROPPED: [&str; 6] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "transfer-encoding",
    "trailer",
    "upgrade",
];

/// Where a relay forwards: the provider origin, the base path the agent is confined to
/// (empty for the whole origin) and the only scheme curl may use.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Upstream {
    origin: String,
    path: String,
    scheme: &'static str,
}

/// Checks a provider base URL a relay may forward to with the kernel's shared target rule
/// (https anywhere, plain http only to loopback, no user, password, query or fragment),
/// then confines the base path. Input: the base URL. Output: the upstream, or
/// `agents_endpoint_refused`.
fn upstream(base_url: &str) -> Result<Upstream, &'static str> {
    let invalid = || UPSTREAM_REFUSED;
    let url = kernel_security::net::target(base_url, kernel_security::net::Query::Refused)
        .map_err(|_| invalid())?
        .url;
    let scheme = match url.scheme() {
        "https" => "https",
        "http" => "http",
        _ => unreachable!("the target rule allows only https and http"),
    };
    let path = url.path().trim_end_matches('/').to_owned();
    if path.len() > TARGET_BYTES_MAX / 2 || !path.bytes().all(target_byte) {
        return Err(invalid());
    }
    Ok(Upstream {
        origin: url.origin().ascii_serialization(),
        path,
        scheme,
    })
}

fn target_byte(byte: u8) -> bool {
    (0x21..=0x7e).contains(&byte) && !matches!(byte, b'"' | b'\\' | b'#')
}

struct Shared {
    upstream: Upstream,
    key: Arc<SecretString>,
    token: RelayToken,
    open: Mutex<Vec<Open>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    stop: AtomicBool,
}

/// One harness connection the relay is serving: its accept number, a handle to shut it
/// down, whether its request carried the token, and the curl child carrying its provider
/// request while one runs.
struct Open {
    id: u64,
    stream: TcpStream,
    authorized: bool,
    upstream: Option<Child>,
}

impl Shared {
    fn open(&self) -> MutexGuard<'_, Vec<Open>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn workers(&self) -> MutexGuard<'_, Vec<JoinHandle<()>>> {
        self.workers.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a slot for a new connection. When all 16 are taken, the oldest connection
    /// whose request has not shown the token is shut down to make room, so callers
    /// without the token cannot starve the agent's own requests.
    /// Output: false when every slot holds an authorized request.
    fn admit(&self, open: Open) -> bool {
        let mut connections = self.open();
        if connections.len() >= CONNECTIONS_MAX {
            let Some(oldest) = connections.iter().position(|open| !open.authorized) else {
                return false;
            };
            let _ = connections.remove(oldest).stream.shutdown(Shutdown::Both);
        }
        connections.push(open);
        assert!(connections.len() <= CONNECTIONS_MAX);
        true
    }

    fn authorize(&self, id: u64) {
        if let Some(open) = self.open().iter_mut().find(|open| open.id == id) {
            open.authorized = true;
        }
    }

    /// Records the curl child of a connection's provider request so stopping the relay can
    /// kill it. Inputs: the connection number and the child. Output: the child back when
    /// the relay is stopping or the connection is gone, for the caller to stop.
    fn attach(&self, id: u64, child: Child) -> Result<(), Child> {
        let mut connections = self.open();
        if self.stop.load(Ordering::Acquire) {
            return Err(child);
        }
        match connections.iter_mut().find(|open| open.id == id) {
            Some(open) => {
                assert!(open.authorized && open.upstream.is_none());
                open.upstream = Some(child);
                Ok(())
            }
            None => Err(child),
        }
    }

    fn detach(&self, id: u64) -> Option<Child> {
        self.open()
            .iter_mut()
            .find(|open| open.id == id)
            .and_then(|open| open.upstream.take())
    }

    fn release(&self, id: u64) {
        let left = {
            let mut connections = self.open();
            let left = connections
                .iter_mut()
                .find(|open| open.id == id)
                .and_then(|open| open.upstream.take());
            connections.retain(|open| open.id != id);
            left
        };
        if let Some(mut child) = left {
            stop(&mut child);
        }
    }
}

/// Where the next relay of this process starts looking in the relay ports, so relays
/// started one after another do not all try the same taken ports first.
static NEXT_RELAY_PORT: AtomicUsize = AtomicUsize::new(0);

/// Binds 127.0.0.1 on the first port of [`kernel_sandbox::ports::RELAY_PORTS`], going
/// round from a start that moves with each relay and process, that no socket holds, bound
/// without `SO_REUSEADDR` so a wildcard listener of this user counts as holding it. Every
/// Open-network sandbox denies binding the whole block, so no agent can take the port. Output:
/// the listener, or the [`first_bound`] error.
fn relay_listener() -> std::io::Result<TcpListener> {
    let block = kernel_sandbox::ports::RELAY_PORTS;
    let ports: Vec<u16> = block.clone().collect();
    let start = NEXT_RELAY_PORT
        .fetch_add(1, Ordering::SeqCst)
        .wrapping_add(usize::try_from(std::process::id()).unwrap_or(0));
    let free = first_bound(
        &ports,
        start,
        kernel_processes::spawn_gate::bind_tcp_std_exclusive,
    );
    let listener = match free {
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            first_bound(&ports, start, closing_bound)?
        }
        free => free?,
    };
    assert!(block.contains(&listener.local_addr()?.port()));
    Ok(listener)
}

/// Binds a port that only closing connections still hold, which the exclusive bind refuses
/// for as long as the system keeps them: every ended relay that served a request leaves
/// its port so. A port something listens on, a wildcard listener included, is left alone.
/// Input: the address. Output: the listener, or `AddrInUse` for a listened port.
fn closing_bound(address: SocketAddr) -> std::io::Result<TcpListener> {
    if TcpStream::connect_timeout(&address, LISTENED_WAIT).is_ok() {
        return Err(std::io::ErrorKind::AddrInUse.into());
    }
    kernel_processes::spawn_gate::bind_tcp_std(address)
}

/// The listener `bind` gives on 127.0.0.1 for the first of `ports`, going round from
/// `start`, skipping a port some socket already holds (`AddrInUse`), one the system keeps
/// from this user, as a Windows excluded port range does (`PermissionDenied`), and one it
/// cannot give (`AddrNotAvailable`). Inputs: the ports, at least one,
/// where to start and the bind. Output: the listener, the first bind error that is not a
/// skipped one, or `AddrInUse` saying every model relay port is taken.
fn first_bound(
    ports: &[u16],
    start: usize,
    bind: impl Fn(SocketAddr) -> std::io::Result<TcpListener>,
) -> std::io::Result<TcpListener> {
    use std::io::ErrorKind;
    assert!(!ports.is_empty());
    for step in 0..ports.len() {
        let port = ports[(start % ports.len() + step) % ports.len()];
        match bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))) {
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::AddrInUse
                        | ErrorKind::PermissionDenied
                        | ErrorKind::AddrNotAvailable
                ) => {}
            bound => return bound,
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AddrInUse,
        "every model relay port is taken",
    ))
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
        handed_bodies()?;
        let token = RelayToken::mint().map_err(|_| UNAVAILABLE)?;
        assert!(is_placeholder(token.as_str()));
        let bound = relay_listener().and_then(|listener| {
            listener.set_nonblocking(true)?;
            let port = listener.local_addr()?.port();
            Ok((listener, port))
        });
        let Ok((listener, port)) = bound else {
            return Err(UNAVAILABLE);
        };
        let shared = Arc::new(Shared {
            upstream,
            key,
            token,
            open: Mutex::new(Vec::new()),
            workers: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
        });
        let accepting = Arc::clone(&shared);
        let (wake, woken) = fd_wait::wake_pair().map_err(|_| UNAVAILABLE)?;
        let accept = std::thread::Builder::new()
            .name("key-relay".into())
            .spawn(move || accept_loop(&listener, &accepting, &woken))
            .map_err(|_| UNAVAILABLE)?;
        assert_ne!(port, 0);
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

    /// The base URL the harness uses instead of the provider's:
    /// `http://127.0.0.1:<port>` followed by the provider's base path.
    #[cfg(test)]
    fn port(&self) -> u16 {
        self.port
    }

    pub(super) fn base_url(&self) -> String {
        format!(
            "http://127.0.0.1:{}{}",
            self.port, self.shared.upstream.path
        )
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.wake.rouse();
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
        let upstreams: Vec<Child> = self
            .shared
            .open()
            .iter_mut()
            .filter_map(|open| {
                let _ = open.stream.shutdown(Shutdown::Both);
                open.upstream.take()
            })
            .collect();
        for mut child in upstreams {
            stop(&mut child);
        }
        let workers = std::mem::take(&mut *self.shared.workers());
        for worker in workers {
            let _ = worker.join();
        }
        assert!(self.shared.open().is_empty());
    }
}

struct Slot<'a>(&'a Shared, u64);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.release(self.1);
    }
}

/// Accepts the harness's connections until the relay stops and hands each to a request
/// thread. While none is waiting it waits for one or the wake, for at most `WAIT_MAX`; after
/// a failed accept it sleeps `POLL`, since a listener whose client cannot be accepted stays
/// ready. Inputs: the non-blocking listener, what the relay's threads share and the wake end.
/// Output: none.
fn accept_loop(listener: &TcpListener, shared: &Arc<Shared>, woken: &Wake) {
    let mut numbered: u64 = 0;
    while !shared.stop.load(Ordering::Acquire) {
        let (stream, peer) = match kernel_processes::spawn_gate::accept_tcp_std(listener) {
            Ok(accepted) => accepted,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                let until = Instant::now() + WAIT_MAX;
                fd_wait::wait_for_clients(&[listener], woken, until, POLL);
                continue;
            }
            Err(_) => {
                std::thread::sleep(POLL);
                continue;
            }
        };
        if !peer.ip().is_loopback() || stream.set_nonblocking(false).is_err() {
            continue;
        }
        let _ = stream.set_read_timeout(Some(CLIENT_TIME));
        let _ = stream.set_write_timeout(Some(CLIENT_TIME));
        let Ok(handle) = stream.try_clone() else {
            continue;
        };
        numbered += 1;
        let id = numbered;
        let open = Open {
            id,
            stream: handle,
            authorized: false,
            upstream: None,
        };
        if !shared.admit(open) {
            let mut stream = stream;
            let _ = refuse(&mut stream, 503);
            continue;
        }
        let serving = Arc::clone(shared);
        let spawned = std::thread::Builder::new()
            .name("key-relay-request".into())
            .spawn(move || {
                let _slot = Slot(&serving, id);
                serve(stream, &serving, id);
            });
        match spawned {
            Ok(worker) => {
                let mut workers = shared.workers();
                workers.retain(|worker| !worker.is_finished());
                workers.push(worker);
            }
            Err(_) => shared.release(id),
        }
    }
}

/// One request the harness sent: method, origin-form target, headers in order with
/// lowercase names, and the whole body.
#[derive(Debug)]
struct Incoming {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// Which header carried the placeholder, so the real key goes back in the same form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyHeader {
    XApiKey,
    Bearer,
    XGoogApiKey,
}

fn serve(mut stream: TcpStream, shared: &Shared, id: u64) {
    let outcome = match stream.try_clone() {
        Ok(reading) => exchange(&mut BufReader::new(reading), &mut stream, shared, id),
        Err(_) => Err(500),
    };
    if let Err(status) = outcome {
        let _ = refuse(&mut stream, status);
    }
    let _ = stream.shutdown(Shutdown::Both);
}

fn refuse(stream: &mut TcpStream, status: u16) -> std::io::Result<()> {
    let body = format!("{{\"error\":\"agents_key_relay_{status}\"}}");
    stream.write_all(
        format!(
            "HTTP/1.1 {status} Relay\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    )
}

fn exchange(
    reader: &mut impl BufRead,
    stream: &mut TcpStream,
    shared: &Shared,
    id: u64,
) -> Result<(), u16> {
    let mut incoming = read_head(reader)?;
    let scheme = authorized(&incoming, &shared.token).ok_or(401_u16)?;
    shared.authorize(id);
    confined(&incoming.target, &shared.upstream)?;
    incoming.body = read_body(reader, &incoming.headers)?;
    let (mut child, mut config, body) = upstream_child(shared, &incoming, scheme)?;
    let input = child.stdin.take();
    let output = child.stdout.take();
    if let Err(mut child) = shared.attach(id, child) {
        kernel_security::secret::wipe(&mut config);
        stop(&mut child);
        return Err(502);
    }
    let written = input.map(|mut input| input.write_all(&config));
    kernel_security::secret::wipe(&mut config);
    let sent = match (written, body) {
        (Some(Ok(())), Some(mut body)) => body.write_all(&incoming.body).is_ok(),
        (Some(Ok(())), None) => true,
        _ => false,
    };
    let relayed = match (sent, output) {
        (true, Some(output)) => relay_reply(&mut BufReader::new(output), stream),
        _ => Err(502),
    };
    if let Some(mut child) = shared.detach(id) {
        stop(&mut child);
    }
    relayed
}

fn stop(child: &mut Child) {
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
    }
    let _ = child.wait();
}

/// Starts curl for one forwarded request. A body goes on a pipe curl inherits at its own
/// number and reads as `/dev/fd/<n>`, so it is never written to disk, where an agent's temp
/// folder grant could read or rewrite it. Inputs: the relay, the request and
/// the credential it goes up with. Output: curl, its config for stdin and the body pipe's
/// write end (none for an empty body), or the status the harness gets.
fn upstream_child(
    shared: &Shared,
    incoming: &Incoming,
    scheme: KeyHeader,
) -> Result<(Child, Vec<u8>, Option<std::io::PipeWriter>), u16> {
    let pipe = if incoming.body.is_empty() {
        None
    } else {
        Some(kernel_processes::spawn_gate::guarded(std::io::pipe).map_err(|_| 500_u16)?)
    };
    let handed = pipe.as_ref().map(|(reader, _)| handed_path(reader));
    let mut config = upstream_config(
        &shared.upstream,
        incoming,
        scheme,
        &shared.key,
        handed.as_deref(),
    )
    .map_err(|_| 400_u16)?;
    let mut command = upstream_command(&shared.upstream);
    let (spawned, body) = match pipe {
        Some((reader, writer)) => (spawn_holding(&mut command, reader), Some(writer)),
        None => (kernel_processes::spawn_gate::spawn(&mut command), None),
    };
    match spawned {
        Ok(child) => Ok((child, config, body)),
        Err(_) => {
            kernel_security::secret::wipe(&mut config);
            Err(502)
        }
    }
}

/// The path curl reads a request body from: the body pipe's read end, at the number curl
/// inherits it under. Input: the read end. Output: `/dev/fd/<n>`.
#[cfg(unix)]
fn handed_path(reader: &std::io::PipeReader) -> PathBuf {
    use std::os::fd::AsRawFd;
    PathBuf::from(format!("/dev/fd/{}", reader.as_raw_fd()))
}

/// Never reached: [`Relay::start`] refuses where curl cannot inherit the body pipe.
/// Input: unused. Output: an empty path.
#[cfg(not(unix))]
fn handed_path(_reader: &std::io::PipeReader) -> PathBuf {
    PathBuf::new()
}

/// Starts curl holding the body pipe's read end at its own number, under the spawn gate, so
/// no other child ever holds it. Inputs: the curl command and the read end. Output: curl.
#[cfg(unix)]
fn spawn_holding(command: &mut Command, reader: std::io::PipeReader) -> std::io::Result<Child> {
    kernel_processes::spawn_gate::spawn_handing(command, reader.into())
}

/// Never reached: [`Relay::start`] refuses where curl cannot inherit the body pipe.
/// Inputs: unused. Output: an `Unsupported` error.
#[cfg(not(unix))]
fn spawn_holding(_command: &mut Command, _reader: std::io::PipeReader) -> std::io::Result<Child> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

/// Lets a relay start where curl can inherit the pipe that carries each request body.
/// Output: Ok.
#[cfg(unix)]
fn handed_bodies() -> Result<(), &'static str> {
    Ok(())
}

/// Refuses a relay where curl cannot inherit the pipe that carries each request body, so no
/// body is ever written to disk. Output: `agents_key_relay_unavailable`.
#[cfg(not(unix))]
fn handed_bodies() -> Result<(), &'static str> {
    Err(UNAVAILABLE)
}

fn read_line(reader: &mut impl BufRead, total: &mut usize) -> Result<String, u16> {
    let mut line = Vec::new();
    reader
        .take(LINE_BYTES_MAX)
        .read_until(b'\n', &mut line)
        .map_err(|_| 400_u16)?;
    *total += line.len();
    if !line.ends_with(b"\n") || *total > HEADER_BYTES_MAX {
        return Err(431);
    }
    line.pop();
    if line.ends_with(b"\r") {
        line.pop();
    }
    String::from_utf8(line).map_err(|_| 400_u16)
}

fn header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

/// Reads the request line and headers only, so the relay can check the token before it
/// reads any body: GET or POST, an origin-form target, at most 100 headers in 64 KiB.
/// Output: the request with an empty body, or the HTTP status to refuse it with.
fn read_head(reader: &mut impl BufRead) -> Result<Incoming, u16> {
    let mut total = 0;
    let line = read_line(reader, &mut total)?;
    let mut words = line.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (words.next(), words.next(), words.next(), words.next())
    else {
        return Err(400);
    };
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(505);
    }
    if !matches!(method, "GET" | "POST") {
        return Err(405);
    }
    if !target.starts_with('/')
        || target.len() > TARGET_BYTES_MAX
        || !target.bytes().all(target_byte)
    {
        return Err(400);
    }
    let mut headers = Vec::new();
    loop {
        let line = read_line(reader, &mut total)?;
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').ok_or(400_u16)?;
        let value = value.trim();
        if !header_name(name) || headers.len() >= HEADERS_MAX || value.chars().any(char::is_control)
        {
            return Err(400);
        }
        headers.push((name.to_ascii_lowercase(), value.to_owned()));
    }
    Ok(Incoming {
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
        body: Vec::new(),
    })
}

/// Reads the body the headers announce: at most 64 MiB by Content-Length or chunks.
/// Inputs: the reader positioned after the headers and the request's headers.
/// Output: the body, or 400, 413 or 501 to refuse it with.
fn read_body(reader: &mut impl BufRead, headers: &[(String, String)]) -> Result<Vec<u8>, u16> {
    let find = |wanted: &str| {
        headers
            .iter()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.as_str())
    };
    let body =
        if find("transfer-encoding").is_some_and(|value| value.eq_ignore_ascii_case("chunked")) {
            read_chunked(reader)?
        } else if find("transfer-encoding").is_some() {
            return Err(501);
        } else {
            let length: usize = find("content-length")
                .map(|value| value.parse().map_err(|_| 400_u16))
                .transpose()?
                .unwrap_or(0);
            if length > BODY_BYTES_MAX {
                return Err(413);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).map_err(|_| 400_u16)?;
            body
        };
    assert!(body.len() <= BODY_BYTES_MAX);
    Ok(body)
}

fn read_chunked(reader: &mut impl BufRead) -> Result<Vec<u8>, u16> {
    let mut body = Vec::new();
    loop {
        let line = read_line(reader, &mut 0)?;
        let size = line.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size, 16).map_err(|_| 400_u16)?;
        if size == 0 {
            let mut trailers = 0;
            while !read_line(reader, &mut trailers)?.is_empty() {}
            return Ok(body);
        }
        assert!(body.len() <= BODY_BYTES_MAX);
        if size > BODY_BYTES_MAX - body.len() {
            return Err(413);
        }
        let start = body.len();
        body.resize(start + size, 0);
        reader.read_exact(&mut body[start..]).map_err(|_| 400_u16)?;
        if !read_line(reader, &mut 0)?.is_empty() {
            return Err(400);
        }
    }
}

/// Finds the placeholder the harness sent: `x-api-key: <token>`,
/// `authorization: Bearer <token>` or, as Google's SDK sends a Gemini key,
/// `x-goog-api-key: <token>`, compared in constant time and looked for in that order. When a
/// harness sends both of the first two, as Claude Code's key helper does, `x-api-key` wins,
/// since provider keys go there. Output: which header carried it, or none when the token is
/// missing or wrong.
fn authorized(incoming: &Incoming, token: &RelayToken) -> Option<KeyHeader> {
    let matches = |value: &str| token.matches(value);
    let presented = |wanted: &'static str| {
        incoming
            .headers
            .iter()
            .filter(move |(name, _)| name == wanted)
            .map(|(_, value)| value.as_str())
    };
    if presented("x-api-key").any(matches) {
        return Some(KeyHeader::XApiKey);
    }
    if presented("authorization")
        .filter_map(|value| value.strip_prefix("Bearer "))
        .any(matches)
    {
        return Some(KeyHeader::Bearer);
    }
    presented("x-goog-api-key")
        .any(matches)
        .then_some(KeyHeader::XGoogApiKey)
}

/// Keeps the agent inside the provider base path: the target's path must be the base path
/// or below it, with no `.` or `..` segment as written or percent-decoded (see
/// [`dot_segment`]). Output: Ok, or 404.
fn confined(target: &str, upstream: &Upstream) -> Result<(), u16> {
    let path = target.split('?').next().unwrap_or_default();
    let inside = upstream.path.is_empty()
        || path == upstream.path
        || path
            .strip_prefix(&upstream.path)
            .is_some_and(|rest| rest.starts_with('/'));
    if !inside || dot_segment(path) {
        return Err(404);
    }
    Ok(())
}

/// Whether a request path holds a `.` or `..` segment as written or after percent-decoding
/// it up to [`DECODE_ROUNDS_MAX`] times, as a provider might; `/` and `\` both end a
/// segment, and a path that still decodes further after the last round counts as one.
/// Input: the path. Output: true when the path must be refused.
fn dot_segment(path: &str) -> bool {
    let mut bytes = path.as_bytes().to_vec();
    for _ in 0..=DECODE_ROUNDS_MAX {
        if bytes
            .split(|byte| matches!(byte, b'/' | b'\\'))
            .any(|segment| segment == b"." || segment == b"..")
        {
            return true;
        }
        let decoded = percent_decoded(&bytes);
        if decoded == bytes {
            return false;
        }
        bytes = decoded;
    }
    true
}

/// Decodes every `%` followed by two hex digits once and keeps every other byte as it is.
/// Input: the bytes. Output: the decoded bytes, never longer than the input.
fn percent_decoded(bytes: &[u8]) -> Vec<u8> {
    let hex = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[index + 1]), hex(bytes[index + 2]))
        {
            decoded.push(high * 16 + low);
            index += 3;
            continue;
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    assert!(decoded.len() <= bytes.len());
    decoded
}

/// Builds the curl config for one forwarded request, which goes only to curl's stdin: the
/// provider URL, method, the harness's headers minus hop-by-hop, encoding and key headers,
/// the real key in the header form the harness used, and the body file.
/// Output: the config bytes, or `agents_key_relay_request`.
fn upstream_config(
    upstream: &Upstream,
    incoming: &Incoming,
    scheme: KeyHeader,
    key: &SecretString,
    body: Option<&Path>,
) -> Result<Vec<u8>, &'static str> {
    let mut pieces = forwarded(upstream, incoming);
    pieces.extend([
        Plain(match scheme {
            KeyHeader::XApiKey => "header = \"x-api-key: ",
            KeyHeader::Bearer => "header = \"Authorization: Bearer ",
            KeyHeader::XGoogApiKey => "header = \"x-goog-api-key: ",
        }),
        Escaped(key.expose()),
        Plain("\"\n"),
    ]);
    body_line(&mut pieces, body)?;
    kernel_security::secret::sized(&pieces).ok_or(REQUEST_REFUSED)
}

fn forwarded<'a>(
    upstream: &'a Upstream,
    incoming: &'a Incoming,
) -> Vec<kernel_security::secret::Piece<'a>> {
    let mut pieces = vec![
        Plain("url = \""),
        Escaped(&upstream.origin),
        Escaped(&incoming.target),
        Plain("\"\nrequest = \""),
        Escaped(&incoming.method),
        Plain("\"\nheader = \"Expect:\"\n"),
    ];
    for (name, value) in &incoming.headers {
        if REQUEST_DROPPED.contains(&name.as_str()) {
            continue;
        }
        pieces.extend([
            Plain("header = \""),
            Escaped(name),
            Plain(": "),
            Escaped(value),
            Plain("\"\n"),
        ]);
    }
    pieces
}

/// Ends a curl config with the body file, when the request has a body.
/// Inputs: the pieces and the body path. Output: Ok, or `agents_key_relay_request`.
fn body_line<'a>(
    pieces: &mut Vec<kernel_security::secret::Piece<'a>>,
    body: Option<&'a Path>,
) -> Result<(), &'static str> {
    if let Some(body) = body {
        let body = body.to_str().ok_or(REQUEST_REFUSED)?;
        pieces.extend([Plain("data-binary = \"@"), Escaped(body), Plain("\"\n")]);
    }
    Ok(())
}

/// Builds the curl command for the provider without running it: no `.curlrc`, no
/// redirects, only the upstream's scheme, streaming output with the reply headers first,
/// and a cleared environment. Its arguments and environment hold no URL, header or key.
fn upstream_command(upstream: &Upstream) -> Command {
    let mut command = Command::new(CURL);
    command
        .arg("-q")
        .args(["--silent", "--no-buffer", "--include", "--globoff"])
        .args(["--proto", &format!("={}", upstream.scheme)])
        .args(["--max-redirs", "0"])
        .args(["--connect-timeout", UPSTREAM_CONNECT_SECS])
        .args(["--max-time", UPSTREAM_TIME_SECS])
        .args(["--config", "-"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

fn relay_reply(output: &mut impl BufRead, stream: &mut TcpStream) -> Result<(), u16> {
    let mut total = 0;
    let (status, headers) = loop {
        let line = read_line(output, &mut total).map_err(|_| 502_u16)?;
        let status: u16 = line
            .strip_prefix("HTTP/")
            .and_then(|rest| rest.split(' ').nth(1))
            .and_then(|code| code.parse().ok())
            .filter(|code| (100..=599).contains(code))
            .ok_or(502_u16)?;
        let mut headers = Vec::new();
        loop {
            let line = read_line(output, &mut total).map_err(|_| 502_u16)?;
            if line.is_empty() {
                break;
            }
            let (name, value) = line.split_once(':').ok_or(502_u16)?;
            if headers.len() < HEADERS_MAX
                && header_name(name)
                && !RESPONSE_DROPPED.contains(&name.to_ascii_lowercase().as_str())
            {
                headers.push(format!("{name}:{value}"));
            }
        }
        if status >= 200 {
            break (status, headers);
        }
    };
    let mut head = format!("HTTP/1.1 {status} Relay\r\n");
    for header in headers {
        head.push_str(&header);
        head.push_str("\r\n");
    }
    head.push_str("Connection: close\r\n\r\n");
    if stream.write_all(head.as_bytes()).is_err() {
        return Ok(());
    }
    let mut buffer = [0_u8; 16 * 1024];
    let mut sent = 0_u64;
    let mut body = output.take(RESPONSE_BYTES_MAX);
    loop {
        let read = match body.read(&mut buffer) {
            Ok(0) | Err(_) => return Ok(()),
            Ok(read) => read,
        };
        sent += read as u64;
        if stream.write_all(&buffer[..read]).is_err() || stream.flush().is_err() {
            return Ok(());
        }
        assert!(sent <= RESPONSE_BYTES_MAX);
    }
}

#[cfg(all(test, unix))]
mod tests;
