use super::{PIPE_INSTANCES_MAX, PIPES_BYTES_MAX, Published, encode_pipes, parse_pipes, pipe_name};
use crazyagent_win_sandbox::pipe::{self, Peer};
use crazyagent_win_sandbox::private;
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsHandle;
use std::path::{Path, PathBuf};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer};
use tokio::sync::{Mutex, mpsc};

/// The D7 pipes file's name in its protected root.
const PIPES_FILE: &str = "pipes";
/// The most entries one sweep of a protected root reads; a root holds a handful.
const ROOT_ENTRIES_MAX: usize = 1024;
/// How many times publish tries the rename over `pipes` while a client holds it open.
const RENAME_TRIES: u32 = 50;
/// The pause between two of those tries; all of them together wait about one second.
const RENAME_PAUSE: Duration = Duration::from_millis(20);
/// Windows' ERROR_ACCESS_DENIED.
const ACCESS_DENIED: i32 = 5;
/// Windows' ERROR_SHARING_VIOLATION: another handle's share mode refuses the access.
const SHARING_VIOLATION: i32 = 32;
/// Windows' ERROR_PIPE_BUSY: every instance of the name is in use, or the cap is reached.
const PIPE_BUSY: i32 = 231;
const _: () = assert!(PIPE_INSTANCES_MAX == pipe::INSTANCES_MAX);
/// How many served streams wait for [`PipeListener::accept`] before the listener waits too.
const ACCEPTED_MAX: usize = 1;
/// How long a client tries a name whose every instance is in use before it gives up.
const BUSY_WAIT: Duration = Duration::from_secs(5);
/// The pause between two tries on a busy name, by a client or by the listener.
const BUSY_PAUSE: Duration = Duration::from_millis(20);
/// The impersonation level a client allows its server, SECURITY_IDENTIFICATION: the server
/// may read who the client is (D9), never act as it.
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;

/// The D8 Windows listener of one owner-class endpoint (DESIGN-0256 D8, advisor 08:2x, leader
/// 08:25): one task serves the pipe name with a fresh instance per client and holds a handle
/// on the name at every step. It also holds its root and its pipes file, so neither is
/// renamed or replaced while it lives (rv-sec2 #702 5a). Dropping it stops that task and
/// deletes the pipes file it still pins; streams handed out live on.
#[derive(Debug)]
pub struct PipeListener {
    accepted: Mutex<mpsc::Receiver<PipeStream>>,
    task: tokio::task::JoinHandle<()>,
    held: Option<Held>,
}

/// What a listener holds open for its life: its root, its pipes file, that file's path and
/// the identity it was published with.
#[derive(Debug)]
struct Held {
    root: File,
    pipes: File,
    path: PathBuf,
    identity: (u64, u64),
}

/// The owned read half of a Windows pipe stream.
pub type OwnedReadHalf = tokio::io::ReadHalf<PipeStream>;
/// The owned write half of a Windows pipe stream.
pub type OwnedWriteHalf = tokio::io::WriteHalf<PipeStream>;
/// The read half of a Windows pipe stream borrowed for one exchange.
pub type ReadHalf<'a> = tokio::io::ReadHalf<&'a mut PipeStream>;
/// The write half of a Windows pipe stream borrowed for one exchange.
pub(crate) type WriteHalf<'a> = tokio::io::WriteHalf<&'a mut PipeStream>;

/// One end of a connected engine pipe: a served client with what D9 read of it when it
/// connected, or a client with the D10 pin its pipes file named for the server.
#[derive(Debug)]
pub struct PipeStream {
    end: End,
}

/// Which end of an engine pipe a [`PipeStream`] holds.
#[derive(Debug)]
enum End {
    Served {
        server: NamedPipeServer,
        peer: io::Result<Peer>,
    },
    Client {
        client: NamedPipeClient,
        expected: pipe::Pin,
    },
}

/// Binds the owner-class endpoint `purpose` in its protected root on Windows (DESIGN-0256
/// D7-D8): a fresh random part, then [`bind_with`] at the caller's instance cap. Must run
/// inside a Tokio runtime. Inputs: the root, the purpose and the cap. Output: the listener.
pub(super) fn bind(root: &Path, purpose: &str, instances: u32) -> io::Result<PipeListener> {
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|_| io::Error::other("pipe_entropy_unavailable"))?;
    bind_with(root, purpose, random, instances)
}

/// Creates the first instance of the endpoint's pipe name, refused when the name exists, and
/// only then publishes the pipes file naming it (V244-WIN-PIPES-LISTENER-REQS, leader 08:08),
/// then starts the task serving the name. Must run inside a Tokio runtime. Inputs: the root,
/// the purpose, the random part and the instance cap, 2 or more. Output: the listener.
pub(super) fn bind_with(
    root: &Path,
    purpose: &str,
    random: [u8; 16],
    instances: u32,
) -> io::Result<PipeListener> {
    assert!(
        (2..=pipe::INSTANCES_MAX).contains(&instances),
        "a listener holds the connected instance while it makes the next"
    );
    let name = name_of(root, purpose, &random)?;
    let first = pipe::instance(&name, true, instances)?;
    let (published, held) = publish_held(root, purpose, random)?;
    assert_eq!(published.random, random);
    let (handed, accepted) = mpsc::channel(ACCEPTED_MAX);
    let task = tokio::spawn(serve(name, instances, first, handed));
    Ok(PipeListener {
        accepted: Mutex::new(accepted),
        task,
        held: Some(held),
    })
}

/// Serves one pipe name until the listener drops (advisor 08:2x): waits for a client on the
/// listening instance, makes its replacement before the connected one is handed out or
/// dropped, reads its client (D9), then hands it to `accept`. A client that connects while
/// every other instance is in use is past the cap: its instance is closed with no byte read, as
/// the Unix listener closes a stream over `clients_max`, and the replacement is made in its
/// place. Inputs: the name, the cap, the listening instance and the sender. Output: none; it
/// ends with the listener or a failed create.
async fn serve(
    name: String,
    instances: u32,
    mut listening: NamedPipeServer,
    handed: mpsc::Sender<PipeStream>,
) {
    loop {
        let connected = listening.connect().await;
        match pipe::instance(&name, false, instances) {
            Ok(next) => {
                let server = std::mem::replace(&mut listening, next);
                if connected.is_err() {
                    drop(server);
                    continue;
                }
                let peer = client_of(&server).await;
                let stream = PipeStream {
                    end: End::Served { server, peer },
                };
                if handed.send(stream).await.is_err() {
                    return;
                }
            }
            Err(error) if error.raw_os_error() == Some(PIPE_BUSY) && !handed.is_closed() => {
                drop(listening);
                let Some(next) = replacement(&name, instances, &handed).await else {
                    return;
                };
                listening = next;
            }
            Err(_) => return,
        }
    }
}

/// Makes the instance that replaces one just closed, so the engine always holds a handle on
/// its name. A busy name means a stream still holds the instance, so it tries again while the
/// listener lives. Inputs: the name, the cap and the sender. Output: the new instance, or None
/// once the listener or the create failed.
async fn replacement(
    name: &str,
    instances: u32,
    handed: &mpsc::Sender<PipeStream>,
) -> Option<NamedPipeServer> {
    loop {
        match pipe::instance(name, false, instances) {
            Ok(next) => return Some(next),
            Err(error) if error.raw_os_error() == Some(PIPE_BUSY) && !handed.is_closed() => {
                tokio::time::sleep(BUSY_PAUSE).await;
            }
            Err(_) => return None,
        }
    }
}

/// Reads who is at the client end of a just connected instance (DESIGN-0140 D9) on a blocking
/// thread, through a duplicate of its handle, so a cancelled read never leaves the check on
/// a closed handle whose value was reused. Input: the server end. Output: the peer, or the
/// error.
async fn client_of(server: &NamedPipeServer) -> io::Result<Peer> {
    let instance = server.as_handle().try_clone_to_owned()?;
    match tokio::task::spawn_blocking(move || pipe::client(instance.as_handle())).await {
        Ok(peer) => peer,
        Err(_) => Err(io::Error::other("pipe_peer_check_stopped")),
    }
}

impl PipeListener {
    /// Accepts one owner-class connection (DESIGN-0256 D8): the next client the listener
    /// served, whose check [`verify_client`] judges. Output: the stream, or
    /// `pipe_listener_stopped` once the listener can serve no more clients.
    pub(crate) async fn accept(&self) -> io::Result<PipeStream> {
        self.accepted
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| io::Error::other("pipe_listener_stopped"))
    }
}

impl PipeStream {
    /// Splits the stream into owned halves that move apart (V244-WIN-ENGINE-WIRING decision
    /// 3). Every check runs on the whole stream before this. Output: the read and write half.
    #[cfg_attr(
        not(test),
        allow(
            dead_code,
            reason = "the owner terminal pump, its first Windows caller, lands in V244-WIN-OWNER-TERMINAL T1"
        )
    )]
    pub fn into_split(self) -> (OwnedReadHalf, OwnedWriteHalf) {
        tokio::io::split(self)
    }

    /// Splits the stream into halves borrowed for one exchange. Output: the read and write
    /// half.
    pub fn split(&mut self) -> (ReadHalf<'_>, WriteHalf<'_>) {
        tokio::io::split(self)
    }
}

impl PipeListener {
    /// The endpoint this listener published, read from the pipes file it holds open, so no
    /// other file named `pipes` can stand in (W3-3). Input: the endpoint's purpose. Output:
    /// the random part and pin, or why the held file is not in the engine's shape.
    pub(super) fn published(&self, purpose: &str) -> io::Result<Published> {
        let held = self
            .held
            .as_ref()
            .expect("a listener holds its pipes file until it closes");
        parse_pipes(&contents(&held.pipes)?, purpose)
            .map_err(|reason| io::Error::new(io::ErrorKind::InvalidData, reason))
    }

    /// Stops serving and deletes the pipes file, reporting a delete that failed: a file a
    /// client is reading, or one that changed since it was published, stays. Output: Ok, or
    /// the delete's error.
    pub(crate) fn close(mut self) -> io::Result<()> {
        self.task.abort();
        self.held.take().map_or(Ok(()), Held::remove)
    }
}

impl Held {
    /// Closes the read hold on the pipes file, deletes the file while it is still the one
    /// published, with the root still held so no folder swap moves the path, then lets the
    /// root go. Output: Ok, or the delete's error.
    fn remove(self) -> io::Result<()> {
        let Self {
            root,
            pipes,
            path,
            identity,
        } = self;
        drop(pipes);
        let removed = private::remove(&path, identity);
        drop(root);
        removed
    }
}

impl Drop for PipeListener {
    /// Stops the serving task and, unless [`PipeListener::close`] ran, deletes the pipes
    /// file the same way, best effort: a file that stays names a start no server answers
    /// for.
    fn drop(&mut self) {
        self.task.abort();
        if let Some(held) = self.held.take() {
            let _ = held.remove();
        }
    }
}

/// Connects to the owner-class endpoint `purpose` in its protected root (DESIGN-0256 D7,
/// D10): the pipe name and the server's pin come from the pipes file, read through the
/// private judge, and a busy name is tried again for up to [`BUSY_WAIT`]. Inputs: the root
/// and the purpose. Output: the client end, whose server [`verify_server`] judges.
pub(super) async fn connect(root: &Path, purpose: &str) -> io::Result<PipeStream> {
    let published = read(root, purpose)?;
    let name = name_of(root, purpose, &published.random)?;
    let expected = pipe::Pin {
        pid: published.pid,
        created: published.created,
    };
    let deadline = tokio::time::Instant::now() + BUSY_WAIT;
    loop {
        match ClientOptions::new()
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&name)
        {
            Ok(client) => {
                return Ok(PipeStream {
                    end: End::Client { client, expected },
                });
            }
            Err(error)
                if error.raw_os_error() == Some(PIPE_BUSY)
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(BUSY_PAUSE).await;
            }
            Err(error) => return Err(error),
        }
    }
}

/// The server side's check of an accepted stream (DESIGN-0140 D9): what was read of its
/// client when it connected is this user, in no AppContainer, unrestricted and at medium or
/// above and at this engine's own level, read once (R6). Input: the stream. Output: Ok,
/// `peer_owner_mismatch`, or the error reading the client.
pub(super) fn verify_client(stream: &PipeStream) -> io::Result<()> {
    let End::Served { peer, .. } = &stream.end else {
        return Err(io::Error::other("a client end has no client to check"));
    };
    let peer = peer.as_ref().map_err(copied)?;
    let user = private::user_sid()?;
    pipe::judge_peer(peer, &user, own_integrity()?)
        .map_err(|_| io::Error::other("peer_owner_mismatch"))
}

/// The client side's check, right after connect and before any byte is written (DESIGN-0256
/// D10): the server is the engine start the pipes file pinned, runs as this user and serves
/// a pipe no lower integrity process labelled. Input: the stream. Output: Ok,
/// `peer_owner_mismatch`, or the error reading the server.
pub(super) fn verify_server(stream: &PipeStream) -> io::Result<()> {
    let End::Client { client, expected } = &stream.end else {
        return Err(io::Error::other("a served end has no server to check"));
    };
    let served = pipe::server(client.as_handle())?;
    let user = private::user_sid()?;
    pipe::judge_server(&served, *expected, &user)
        .map_err(|_| io::Error::other("peer_owner_mismatch"))
}

/// This engine's integrity level, read from its token on the first check and kept, as a
/// process's level never changes. Output: the level, or the Windows error of that read.
fn own_integrity() -> io::Result<u32> {
    static OWN: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    if let Some(level) = OWN.get() {
        return Ok(*level);
    }
    let level = pipe::own_integrity()?;
    Ok(*OWN.get_or_init(|| level))
}

/// A copy of an error a stream keeps, for a check judged more than once. Input: the error.
/// Output: an error with the same Windows code, or of the same kind and text.
fn copied(error: &io::Error) -> io::Error {
    match error.raw_os_error() {
        Some(code) => io::Error::from_raw_os_error(code),
        None => io::Error::new(error.kind(), error.to_string()),
    }
}

/// The pipe name of the endpoint `purpose` in a protected root (DESIGN-0256 D7): the root's
/// final path as Windows resolves it, hashed into [`pipe_name`] with the random part.
/// Inputs: the root, the purpose and the random part. Output: the name, or the error
/// resolving the root.
pub(super) fn name_of(root: &Path, purpose: &str, random: &[u8; 16]) -> io::Result<String> {
    let resolved: Vec<u16> = std::fs::canonicalize(root)?
        .as_os_str()
        .encode_wide()
        .collect();
    Ok(pipe_name(&resolved, purpose, random))
}

impl AsyncRead for PipeStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match &mut self.get_mut().end {
            End::Served { server, .. } => std::pin::Pin::new(server).poll_read(context, buffer),
            End::Client { client, .. } => std::pin::Pin::new(client).poll_read(context, buffer),
        }
    }
}

impl AsyncWrite for PipeStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        match &mut self.get_mut().end {
            End::Served { server, .. } => std::pin::Pin::new(server).poll_write(context, bytes),
            End::Client { client, .. } => std::pin::Pin::new(client).poll_write(context, bytes),
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        match &mut self.get_mut().end {
            End::Served { server, .. } => std::pin::Pin::new(server).poll_flush(context),
            End::Client { client, .. } => std::pin::Pin::new(client).poll_flush(context),
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        match &mut self.get_mut().end {
            End::Served { server, .. } => std::pin::Pin::new(server).poll_shutdown(context),
            End::Client { client, .. } => std::pin::Pin::new(client).poll_shutdown(context),
        }
    }
}

/// Removes the staged pipes files earlier starts left in a held root, each judged private
/// before it goes, and leaves every other entry (rv-code2 #554 N4). Input: the root. Output:
/// Ok, or the error reading the root, judging a leftover or removing it.
fn sweep(root: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(root)?.take(ROOT_ENTRIES_MAX) {
        let name = entry?.file_name();
        let Some(name) = name.to_str().filter(|name| staged_name(name)) else {
            continue;
        };
        let leftover = root.join(name);
        let identity = private::identity(&private::read_only(&leftover)?)?;
        private::remove(&leftover, identity)?;
    }
    Ok(())
}

/// Renames the staged pipes file over `pipes` (rv-code2 #554 N3). A client reading `pipes`
/// holds it without delete sharing for the moment its read takes, so a rename refused for
/// that is tried again, at most [`RENAME_TRIES`] times. Inputs: the staged file and the
/// target. Output: Ok, or the last rename error.
fn replace(staged: &Path, target: &Path) -> io::Result<()> {
    let mut tries = 1;
    loop {
        match std::fs::rename(staged, target) {
            Err(error) if held_open(&error) && tries < RENAME_TRIES => {
                tries += 1;
                std::thread::sleep(RENAME_PAUSE);
            }
            done => return done,
        }
    }
}

/// Whether a rename failed because another handle holds the target open: Windows' sharing
/// violation, or access denied, which a rename over a file open without delete sharing may
/// return. Input: the error. Output: whether to try again.
fn held_open(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(SHARING_VIOLATION | ACCESS_DENIED)
    )
}

/// Whether a root entry is a staged pipes file: `pipes.`, 16 lowercase hex, `.new`. Input:
/// the entry name. Output: whether publish made it.
fn staged_name(name: &str) -> bool {
    name.strip_prefix(PIPES_FILE)
        .and_then(|rest| rest.strip_prefix('.'))
        .and_then(|rest| rest.strip_suffix(".new"))
        .is_some_and(|hex| {
            hex.len() == 16
                && hex
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// Publishes a start of the endpoint `purpose` in its protected root (DESIGN-0256 D7, leader
/// 07:46), keeping nothing open: [`publish_held`] with its holds dropped. Inputs: the root,
/// the purpose and the random part. Output: what was published.
#[cfg(test)]
pub(super) fn publish(root: &Path, purpose: &str, random: [u8; 16]) -> io::Result<Published> {
    publish_held(root, purpose, random).map(|(published, _)| published)
}

/// Publishes a start of the endpoint `purpose` in its protected root: the caller's random
/// part and this engine's pin, staged in a file created private and closed to lower
/// integrity opens before its first byte (#555 N1, #562 F1), renamed over `pipes` in the held
/// root, then read back through the private judge from the handle that keeps it held. A
/// `pipes` file it refuses stays, and one naming another endpoint is refused with
/// `pipes_purpose_taken`, as a root holds one endpoint (V244-WIN-ENGINE-WIRING decision 1).
/// Inputs: the root, the purpose and the random part. Output: what was published and the
/// holds on the root and the file.
fn publish_held(root: &Path, purpose: &str, random: [u8; 16]) -> io::Result<(Published, Held)> {
    let held = private::dir(root)?;
    let target = root.join(PIPES_FILE);
    match private::read_only(&target) {
        Ok(kept) => {
            if parse_pipes(&contents(&kept)?, purpose) == Err(OTHER_ENDPOINT) {
                return Err(io::Error::other("pipes_purpose_taken"));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    sweep(root)?;
    let mut stage = [0; 8];
    getrandom::fill(&mut stage).map_err(|_| io::Error::other("pipe_entropy_unavailable"))?;
    let pin = pipe::own_pin()?;
    let published = Published {
        random,
        pid: pin.pid,
        created: pin.created,
    };
    let stage: String = stage.iter().map(|byte| format!("{byte:02x}")).collect();
    let staged = root.join(format!("{PIPES_FILE}.{stage}.new"));
    let mut file = private::secret_file(&staged)?;
    let staged_identity = private::identity(&file);
    let written = file
        .write_all(encode_pipes(purpose, &published).as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written.and_then(|()| replace(&staged, &target)) {
        if let Ok(identity) = staged_identity {
            let _ = private::remove(&staged, identity);
        }
        return Err(error);
    }
    private::sync_folder(root)?;
    let pipes = private::read_only(&target)?;
    let read_back = parse_pipes(&contents(&pipes)?, purpose)
        .map_err(|reason| io::Error::new(io::ErrorKind::InvalidData, reason))?;
    if read_back != published {
        return Err(io::Error::other(
            "the pipes file changed while the engine published it",
        ));
    }
    let identity = private::identity(&pipes)?;
    Ok((
        published,
        Held {
            root: held,
            pipes,
            path: target,
            identity,
        },
    ))
}

/// The reason `parse_pipes` gives for a pipes file of another endpoint.
const OTHER_ENDPOINT: &str = "the pipes file names another endpoint";

/// Reads an opened pipes file's bytes, at most one past [`PIPES_BYTES_MAX`]. Input: the
/// file. Output: the bytes, or the read error.
fn contents(file: &File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(PIPES_BYTES_MAX + 1);
    let mut reader = file;
    reader.seek(io::SeekFrom::Start(0))?;
    reader
        .take(PIPES_BYTES_MAX as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Says whether a checked engine serves the endpoint `purpose` in its root now, without a
/// runtime and writing no byte (V244-WIN-ENGINE-WIRING decision 6): the name and pin come
/// from the pipes file, the instance is opened once, its server must pass the client's whole
/// check (pin, token rule, label), and a busy name is tried for at most [`BUSY_WAIT`].
/// Inputs: the root and the purpose. Output: the answer; any failure reads false.
pub(super) fn answering(root: &Path, purpose: &str) -> bool {
    let Ok(published) = read(root, purpose) else {
        return false;
    };
    let Ok(name) = name_of(root, purpose, &published.random) else {
        return false;
    };
    let expected = pipe::Pin {
        pid: published.pid,
        created: published.created,
    };
    let deadline = std::time::Instant::now() + BUSY_WAIT;
    loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&name)
        {
            Ok(client) => {
                let judged = pipe::server(client.as_handle()).and_then(|served| {
                    let user = private::user_sid()?;
                    pipe::judge_server(&served, expected, &user).map_err(io::Error::other)
                });
                return judged.is_ok();
            }
            Err(error)
                if error.raw_os_error() == Some(PIPE_BUSY)
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(BUSY_PAUSE);
            }
            Err(_) => return false,
        }
    }
}

/// Reads the endpoint `purpose`'s D7 pipes file in its protected root through the private
/// judge, so only a file private to this user names a pipe or its server (DESIGN-0256 D7).
/// Inputs: the root and the purpose. Output: what the engine published, or why the file is
/// not trusted.
pub(super) fn read(root: &Path, purpose: &str) -> io::Result<Published> {
    let file = private::read_only(&root.join(PIPES_FILE))?;
    parse_pipes(&contents(&file)?, purpose)
        .map_err(|reason| io::Error::new(io::ErrorKind::InvalidData, reason))
}
