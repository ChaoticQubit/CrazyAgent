use std::future::Future;
use std::io;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::JoinSet;

use crate::endpoint::{self, Listener, Stream};

/// The request timeouts a host and the engine accept, in milliseconds, both ends included.
pub const TIMEOUT_MS_BOUNDS: RangeInclusive<u64> = 10..=30000;

/// The file name of the host's endpoint in its state root: the socket on Unix and the pipe
/// purpose on Windows.
pub const ENDPOINT_NAME: &str = "host.sock";

/// The most body bytes one reply frame may carry. A reply of a full `after` page or a full
/// call output fits; a client refuses a longer length before it allocates.
pub const REPLY_BYTES_MAX: usize = 2 * 1024 * 1024;

/// The longest the host's handler may run for one request, in milliseconds. Past it the stream
/// is dropped with no frame.
pub const HANDLER_MS_MAX: u64 = 10_000;

/// The whole of one client exchange, connect included, in milliseconds.
pub const EXCHANGE_MS: u64 = 15_000;

/// How long the host waits for a client's request, and again for it to take the reply, in
/// milliseconds: long enough for a client on a loaded machine to get to its write.
pub const HOST_REQUEST_MS: u64 = 2_000;

/// The version a `hello` request carries.
pub const WIRE_VERSION: u32 = 1;

/// The reply body the host sends in place of a reply over [`REPLY_BYTES_MAX`].
pub const REPLY_TOO_LARGE: &[u8] = br#"{"refused":"reply_too_large"}"#;

const _: () = assert!(REPLY_BYTES_MAX >= sdk::wire::CALL_BYTES_MAX + 12);
const _: () = assert!(REPLY_BYTES_MAX <= u32::MAX as usize);
const _: () = assert!(REPLY_TOO_LARGE.len() <= REPLY_BYTES_MAX);
const _: () = assert!(2 * HOST_REQUEST_MS + HANDLER_MS_MAX < EXCHANGE_MS);

/// The most body bytes one request frame may carry; a longer frame is refused unread.
pub const FRAME_BYTES_MAX: usize = 64 * 1024;

/// How a host bounds its clients and their queues. The engine's settings hold the same five
/// values and check them here. Fields: the request queue, the clients served at once, the
/// request timeout in milliseconds, the events kept for replay and the bulk queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientLimits {
    pub queue_capacity: usize,
    pub clients_max: usize,
    pub timeout_ms: u64,
    pub events_retained: usize,
    pub bulk_queue_capacity: usize,
}

impl Default for ClientLimits {
    fn default() -> Self {
        Self {
            queue_capacity: 32,
            clients_max: 16,
            timeout_ms: 1000,
            events_retained: 128,
            bulk_queue_capacity: 64,
        }
    }
}

impl ClientLimits {
    /// Checks each limit against its range: queues 1 to 1024, clients 1 to 128, the timeout
    /// in [`TIMEOUT_MS_BOUNDS`], events 1 to 256. No input. Output: Ok, or
    /// `setting exceeds supported bounds`.
    pub fn check(&self) -> io::Result<()> {
        if !(1..=1024).contains(&self.queue_capacity)
            || !(1..=128).contains(&self.clients_max)
            || !TIMEOUT_MS_BOUNDS.contains(&self.timeout_ms)
            || !(1..=256).contains(&self.events_retained)
            || !(1..=1024).contains(&self.bulk_queue_capacity)
        {
            return Err(io::Error::other("setting exceeds supported bounds"));
        }
        assert!(self.clients_max > 0 && self.timeout_ms > 0);
        Ok(())
    }
}

/// Binds the host's listener at `path` once the limits are checked: an owner-only parent
/// folder, a dead socket of this user replaced and nothing else, the new socket sealed at
/// 0600 ([`endpoint::bind_owner_socket`]), for `clients_max` streams. Inputs: the socket
/// path and the limits. Output: the listener, or the refusal.
#[cfg(unix)]
pub async fn bind(path: &Path, limits: &ClientLimits) -> io::Result<Listener> {
    limits.check()?;
    let timeout = Duration::from_millis(limits.timeout_ms);
    endpoint::bind_owner_socket(path, limits.clients_max, timeout).await
}

/// Binds the host's listener at `path` once the limits are checked.
///
/// The listener is the named pipe of the path's protected root and its file name, published
/// in that root for `clients_max` streams and one more ([`endpoint::owner_listener`]): the
/// extra stream is the client past the cap, which [`serve`] receives and closes unread as the
/// Unix listener does, where a pipe at its instance cap would instead hold that client until
/// a stream ended and then serve it. Inputs: the endpoint path and the limits. Output: the
/// listener.
///
/// # Errors
///
/// `setting exceeds supported bounds` when a limit is outside its range, before any pipe is
/// made. Otherwise what [`endpoint::owner_listener`] refuses: a path that is not a plain
/// purpose in a root, a root this user does not hold privately, a root whose pipes file names
/// another endpoint, or the Windows error creating the pipe.
#[cfg(windows)]
pub async fn bind(path: &Path, limits: &ClientLimits) -> io::Result<Listener> {
    limits.check()?;
    endpoint::owner_listener(path, limits.clients_max + 1)
}

/// Serves clients until an accept fails: at most `clients_max` at once, one over that closed
/// before any byte is read, each checked as this user's before its one request is read and
/// answered by `handler`. The peer check and the request read share `timeout_ms`, the handler
/// gets [`HANDLER_MS_MAX`], and the reply write gets a second `timeout_ms`. The reply goes as
/// one frame: its length as a big-endian u32, then the handler's bytes. An empty reply, a
/// handler past its limit or a handler that panicked sends no frame; a reply over
/// [`REPLY_BYTES_MAX`] sends [`REPLY_TOO_LARGE`] in its place.
///
/// Inputs: the listener, the limits and the handler from a request frame (length first) to the
/// reply body. Output: the accept error.
///
/// # Errors
///
/// `setting exceeds supported bounds` for a limit outside its range, or
/// `timeouts_exceed_exchange` unless `2 * timeout_ms + HANDLER_MS_MAX < EXCHANGE_MS`, both
/// before any accept.
pub async fn serve<H, F>(listener: Listener, limits: ClientLimits, handler: H) -> io::Result<()>
where
    H: Fn(Vec<u8>) -> F + Send + Sync + 'static,
    F: Future<Output = Vec<u8>> + Send + 'static,
{
    serve_checked(
        listener,
        limits,
        HANDLER_MS_MAX,
        handler,
        endpoint::verify_client,
    )
    .await
}

/// [`serve`] with a handler that is also told the client's process id, as the kernel gives it
/// for the accepted stream, or none where the system gives none.
///
/// # Errors
///
/// As [`serve`].
pub async fn serve_peers<H, F>(
    listener: Listener,
    limits: ClientLimits,
    handler: H,
) -> io::Result<()>
where
    H: Fn(Vec<u8>, Option<u32>) -> F + Send + Sync + 'static,
    F: Future<Output = Vec<u8>> + Send + 'static,
{
    accepting(
        listener,
        limits,
        HANDLER_MS_MAX,
        handler,
        endpoint::verify_client,
    )
    .await
}

/// [`serve`] with the handler's limit and the peer check given, so a row can refuse a peer of
/// this user or cut a hung handler short. Inputs: as for [`serve`], the handler limit in
/// milliseconds, and the check run on each accepted stream before its first read. Output: the
/// accept error, or the refusal before any accept.
pub(crate) async fn serve_checked<H, F>(
    listener: Listener,
    limits: ClientLimits,
    handler_ms: u64,
    handler: H,
    peer_check: fn(&Stream) -> io::Result<()>,
) -> io::Result<()>
where
    H: Fn(Vec<u8>) -> F + Send + Sync + 'static,
    F: Future<Output = Vec<u8>> + Send + 'static,
{
    let handler = move |request, _| handler(request);
    accepting(listener, limits, handler_ms, handler, peer_check).await
}

/// The accept loop behind every serving form. Inputs and output: as [`serve_checked`], with a
/// handler told the client's process id.
async fn accepting<H, F>(
    listener: Listener,
    limits: ClientLimits,
    handler_ms: u64,
    handler: H,
    peer_check: fn(&Stream) -> io::Result<()>,
) -> io::Result<()>
where
    H: Fn(Vec<u8>, Option<u32>) -> F + Send + Sync + 'static,
    F: Future<Output = Vec<u8>> + Send + 'static,
{
    limits.check()?;
    if 2 * limits.timeout_ms + handler_ms >= EXCHANGE_MS {
        return Err(io::Error::other("timeouts_exceed_exchange"));
    }
    let handler = Arc::new(handler);
    let deadlines = Deadlines {
        io: Duration::from_millis(limits.timeout_ms),
        handler: Duration::from_millis(handler_ms),
    };
    let mut clients = JoinSet::new();
    let result = loop {
        let accepted = endpoint::owner_accept(&listener).await;
        while let Some(joined) = clients.try_join_next() {
            if let Err(error) = joined
                && error.is_panic()
            {
                eprintln!("host_client_panicked");
            }
        }
        let stream = match accepted {
            Ok(stream) => stream,
            Err(error) => break Err(error),
        };
        if clients.len() >= limits.clients_max {
            drop(stream);
            continue;
        }
        let handler = Arc::clone(&handler);
        clients.spawn(serve_client(stream, handler, deadlines, peer_check));
        assert!(clients.len() <= limits.clients_max);
    };
    clients.abort_all();
    while clients.join_next().await.is_some() {}
    assert!(clients.is_empty());
    result
}

/// The time each stage of one client's exchange gets.
#[derive(Clone, Copy)]
struct Deadlines {
    io: Duration,
    handler: Duration,
}

/// Builds the reply frame for a handler's body and wipes the body. Input: the body. Output: the
/// length then the body, the [`REPLY_TOO_LARGE`] frame for a body over [`REPLY_BYTES_MAX`], or
/// none for an empty body.
fn reply_frame(mut body: Vec<u8>) -> Option<Vec<u8>> {
    let mut body = endpoint::Wiping::new(&mut body);
    let body = body.buffer();
    if body.is_empty() {
        return None;
    }
    let sent: &[u8] = if body.len() > REPLY_BYTES_MAX {
        REPLY_TOO_LARGE
    } else {
        body
    };
    let length = u32::try_from(sent.len()).expect("REPLY_BYTES_MAX fits a u32");
    let mut frame = Vec::with_capacity(sent.len() + 4);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(sent);
    assert_eq!(frame.len(), sent.len() + 4);
    Some(frame)
}

/// One client's exchange: the peer check and one frame of at most [`FRAME_BYTES_MAX`] body
/// bytes under the io deadline, the handler under its own, then the reply frame under a second
/// io deadline and a clean close. A refusal, an error, a deadline or an empty reply drops the
/// stream with no frame. Inputs: the stream, the handler, the deadlines and the peer check. No
/// output.
async fn serve_client<H, F>(
    mut stream: Stream,
    handler: Arc<H>,
    deadlines: Deadlines,
    peer_check: fn(&Stream) -> io::Result<()>,
) where
    H: Fn(Vec<u8>, Option<u32>) -> F + Send + Sync + 'static,
    F: Future<Output = Vec<u8>> + Send + 'static,
{
    let process = endpoint::client_process(&stream);
    let reading = async {
        peer_check(&stream)?;
        endpoint::read_frame(&mut stream, FRAME_BYTES_MAX).await
    };
    let Ok(Ok(request)) = tokio::time::timeout(deadlines.io, reading).await else {
        return;
    };
    let Ok(reply) = tokio::time::timeout(deadlines.handler, handler(request, process)).await else {
        return;
    };
    let Some(mut frame) = reply_frame(reply) else {
        return;
    };
    let writing = async {
        endpoint::write_reply(&mut stream, &mut frame).await?;
        stream.shutdown().await
    };
    let _ = tokio::time::timeout(deadlines.io, writing).await;
}

/// Connects to the host at `path` and checks it runs as this user, all under `timeout`.
/// Inputs: the socket path and the timeout. Output: the stream, `peer_owner_mismatch`, the
/// connect error, or `connect_timed_out`.
pub async fn connect(path: &Path, timeout: Duration) -> io::Result<Stream> {
    let connecting = async {
        let stream = endpoint::owner_connect(path).await?;
        endpoint::verify_server(&stream)?;
        Ok::<Stream, io::Error>(stream)
    };
    tokio::time::timeout(timeout, connecting)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect_timed_out"))?
}

/// Names the host's endpoint inside its state root. Input: the state root.
/// Output: the endpoint path, [`ENDPOINT_NAME`] in that root.
pub fn host_endpoint(state_root: &Path) -> PathBuf {
    state_root.join(ENDPOINT_NAME)
}

/// Whether a read or write error is how a platform reports a stream the peer closed.
fn peer_closed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::UnexpectedEof
    )
}

/// Reads until `buffer` is full or the peer closes. Inputs: the stream and the buffer.
/// Output: how many bytes were read; a close or a reset ends the read without an error.
async fn fill(stream: &mut Stream, buffer: &mut [u8]) -> io::Result<usize> {
    let mut read = 0;
    while read < buffer.len() {
        match stream.read(&mut buffer[read..]).await {
            Ok(0) => break,
            Ok(count) => read += count,
            Err(error) if peer_closed(&error) => break,
            Err(error) => return Err(error),
        }
    }
    Ok(read)
}

/// Reads one reply frame. Input: the stream after the request. Output: the body, or
/// `host_unanswered` when the stream ends before the four length bytes, `invalid_frame_length`
/// for a length of zero, `reply_too_long` for a length over [`REPLY_BYTES_MAX`] (refused
/// before any body is allocated), or `reply_truncated` when the stream ends inside the body.
async fn read_reply(stream: &mut Stream) -> io::Result<Vec<u8>> {
    let mut head = [0u8; 4];
    if fill(stream, &mut head).await? < head.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "host_unanswered",
        ));
    }
    let length = u32::from_be_bytes(head) as usize;
    if length == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid_frame_length",
        ));
    }
    if length > REPLY_BYTES_MAX {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "reply_too_long"));
    }
    let mut body = vec![0; length];
    if fill(stream, &mut body).await? < length {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "reply_truncated",
        ));
    }
    assert_eq!(body.len(), length);
    Ok(body)
}

/// Sends one request to the host at `path` and reads its one reply frame, all under `timeout`.
///
/// The body goes as one length-first frame and the reply comes back the same way, so a stream
/// that closes with no frame is always an error, never an empty answer. Inputs: the endpoint
/// path, the request body of 1 to [`FRAME_BYTES_MAX`] bytes and the timeout, [`EXCHANGE_MS`]
/// for a client. Output: the reply body, 1 to [`REPLY_BYTES_MAX`] bytes.
///
/// # Errors
///
/// `invalid_frame_length` for a request body outside its bounds, before any connect, or a
/// reply frame of length zero; what [`connect`] refuses other than its timeout; `host_unanswered`
/// when the stream closes or resets before four reply bytes; `reply_too_long` for a reply
/// length over [`REPLY_BYTES_MAX`]; `reply_truncated` when the stream ends inside the reply;
/// `exchange_timed_out` when the whole exchange, connect included, passes `timeout`; or the
/// error reading or writing the stream.
pub async fn exchange(path: &Path, body: &[u8], timeout: Duration) -> io::Result<Vec<u8>> {
    if body.is_empty() || body.len() > FRAME_BYTES_MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid_frame_length",
        ));
    }
    let length = u32::try_from(body.len()).expect("FRAME_BYTES_MAX fits a u32");
    let asking = async {
        let mut stream = endpoint::owner_connect(path).await?;
        endpoint::verify_server(&stream)?;
        let mut frame = Vec::with_capacity(body.len() + 4);
        frame.extend_from_slice(&length.to_be_bytes());
        frame.extend_from_slice(body);
        let mut frame = endpoint::Wiping::new(&mut frame);
        match stream.write_all(frame.buffer()).await {
            Ok(()) => {}
            Err(error) if peer_closed(&error) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "host_unanswered",
                ));
            }
            Err(error) => return Err(error),
        }
        read_reply(&mut stream).await
    };
    tokio::time::timeout(timeout, asking)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "exchange_timed_out"))?
}
