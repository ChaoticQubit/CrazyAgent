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

/// The most reply bytes a client reads before it refuses the reply.
pub const REPLY_BYTES_MAX: usize = 1024 * 1024;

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
/// in that root for `clients_max` streams ([`endpoint::owner_listener`]). Inputs: the
/// endpoint path and the limits. Output: the listener.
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
    endpoint::owner_listener(path, limits.clients_max)
}

/// Serves clients until an accept fails: at most `clients_max` at once, one over that closed
/// before any byte is read, each checked as this user's before its one request is read and
/// answered by `handler` under `timeout_ms`. Inputs: the listener, the limits and the
/// handler from a request frame (length first) to the reply bytes. Output: the accept error.
pub async fn serve<H, F>(listener: Listener, limits: ClientLimits, handler: H) -> io::Result<()>
where
    H: Fn(Vec<u8>) -> F + Send + Sync + 'static,
    F: Future<Output = Vec<u8>> + Send + 'static,
{
    serve_checked(listener, limits, handler, endpoint::verify_client).await
}

/// [`serve`] with the peer check given, so a row can refuse a peer of this user. Inputs: as
/// for [`serve`], and the check run on each accepted stream before its first read. Output:
/// the accept error, or the limits' refusal before any accept.
pub(crate) async fn serve_checked<H, F>(
    listener: Listener,
    limits: ClientLimits,
    handler: H,
    peer_check: fn(&Stream) -> io::Result<()>,
) -> io::Result<()>
where
    H: Fn(Vec<u8>) -> F + Send + Sync + 'static,
    F: Future<Output = Vec<u8>> + Send + 'static,
{
    limits.check()?;
    let handler = Arc::new(handler);
    let timeout = Duration::from_millis(limits.timeout_ms);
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
        clients.spawn(serve_client(stream, handler, timeout, peer_check));
        assert!(clients.len() <= limits.clients_max);
    };
    clients.abort_all();
    while clients.join_next().await.is_some() {}
    assert!(clients.is_empty());
    result
}

/// One client's exchange under `timeout`: the peer check, one frame of at most
/// [`FRAME_BYTES_MAX`] body bytes, the handler's reply, then a clean close. A refusal, an
/// error or the timeout drops the stream unanswered. Inputs: the stream, the handler, the
/// timeout and the peer check. No output.
async fn serve_client<H, F>(
    mut stream: Stream,
    handler: Arc<H>,
    timeout: Duration,
    peer_check: fn(&Stream) -> io::Result<()>,
) where
    H: Fn(Vec<u8>) -> F + Send + Sync + 'static,
    F: Future<Output = Vec<u8>> + Send + 'static,
{
    let exchange = async {
        peer_check(&stream)?;
        let frame = endpoint::read_frame(&mut stream, FRAME_BYTES_MAX).await?;
        let reply = handler(frame).await;
        stream.write_all(&reply).await?;
        Ok::<(), io::Error>(())
    };
    if let Ok(Ok(())) = tokio::time::timeout(timeout, exchange).await {
        let _ = stream.shutdown().await;
    }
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

/// Sends one request to the host at `path` and reads its whole reply, all under `timeout`.
///
/// The body goes as one length-first frame; the reply is read to the end of the stream, which
/// the host closes after answering; a stream the host closed without a byte reads as empty on
/// every platform. Inputs: the endpoint path, the request body of 1 to
/// [`FRAME_BYTES_MAX`] bytes and the timeout. Output: the reply bytes, empty when the host
/// answered nothing.
///
/// # Errors
///
/// `invalid_frame_length` for a body outside its bounds, before any connect; what [`connect`]
/// refuses; `reply_too_long` when the reply passes [`REPLY_BYTES_MAX`]; `connect_timed_out`
/// when the whole exchange passes `timeout`; or the error reading or writing the stream.
pub async fn exchange(path: &Path, body: &[u8], timeout: Duration) -> io::Result<Vec<u8>> {
    if body.is_empty() || body.len() > FRAME_BYTES_MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid_frame_length",
        ));
    }
    let length = u32::try_from(body.len()).expect("FRAME_BYTES_MAX fits a u32");
    let asking = async {
        let mut stream = connect(path, timeout).await?;
        let mut frame = length.to_be_bytes().to_vec();
        frame.extend_from_slice(body);
        stream.write_all(&frame).await?;
        let mut reply = Vec::new();
        let limit = REPLY_BYTES_MAX as u64 + 1;
        match (&mut stream).take(limit).read_to_end(&mut reply).await {
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::BrokenPipe
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::ConnectionAborted
                ) => {}
            Err(error) => return Err(error),
        }
        if reply.len() > REPLY_BYTES_MAX {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "reply_too_long"));
        }
        assert!(reply.len() <= REPLY_BYTES_MAX);
        Ok(reply)
    };
    tokio::time::timeout(timeout, asking)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "connect_timed_out"))?
}
