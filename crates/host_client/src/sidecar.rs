//! Starting the host that ships beside a client, or reaching the one that already serves.

use std::fmt;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use bus_gateway::listener;

/// How long a start waits for the host's serving line, far above any start the host makes.
const START_WAIT: Duration = Duration::from_secs(30);

/// How often [`reach`] looks again for a host that holds its lock and has not bound yet.
const ANSWER_STEP: Duration = Duration::from_millis(50);

/// The host argument that ends it when its stdin closes.
#[cfg(any(test, not(unix)))]
const STOP_WITH_STDIN: &str = "--stop-with-stdin";

/// What a host puts before the words its owner is to read, such as why it will not start.
const SAYS: &str = "host_says ";

/// The most lines of a serving host that wait to be shown; more are dropped.
const WORDS_MAX: usize = 16;

/// Why a sidecar did not come up.
#[derive(Debug)]
pub enum LinkError {
    Spawn(io::Error),
    Refused(String),
    /// The words the host has for its owner.
    Says(String),
    TimedOut(String),
}

impl std::error::Error for LinkError {}

impl fmt::Display for LinkError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(error) => write!(out, "host_spawn_failed {error}"),
            Self::Refused(text) => write!(out, "host_exited {text}"),
            Self::Says(words) => out.write_str(words),
            Self::TimedOut(text) => write!(out, "host_start_timed_out {text}"),
        }
    }
}

/// The host argument that starts it to outlive the shell, so agents keep running when the
/// window closes.
#[cfg(unix)]
const BACKGROUND: &str = "--background";

/// The host program's path beside the running client executable.
/// Input: the shell executable. Output: the host's file next to it.
pub fn host_program_beside(exe: &Path) -> PathBuf {
    exe.with_file_name(format!("crazyagent-host{}", std::env::consts::EXE_SUFFIX))
}

/// The host program's path beside the shell executable's resolved file, so a symlinked launch
/// finds the host next to the link's target.
/// Input: the shell executable as the OS reports it.
/// Output: the host's file beside the resolved executable.
///
/// # Errors
///
/// When the executable cannot be resolved.
pub fn host_program_for(exe: &Path) -> io::Result<PathBuf> {
    Ok(host_program_beside(&exe.canonicalize()?))
}

fn bytes_of_hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            let digit = |byte: u8| match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                _ => None,
            };
            Some(digit(pair[0])? << 4 | digit(pair[1])?)
        })
        .collect()
}

#[cfg(unix)]
fn path_of_hex(text: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let native = bytes_of_hex(text).map(std::ffi::OsString::from_vec);
    native.map(PathBuf::from)
}

#[cfg(windows)]
fn path_of_hex(text: &str) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let bytes = bytes_of_hex(text)?;
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    Some(PathBuf::from(std::ffi::OsString::from_wide(&units)))
}

const MALFORMED: &str = "host_serving_record_malformed";

/// The endpoint of a host that already serves, from the line a second host prints before it
/// gives way. Input: one stderr line. Output: as [`endpoint_of`].
pub fn running_of(line: &str) -> Option<Result<PathBuf, &'static str>> {
    let token = line.strip_prefix("host_running endpoint_hex=")?;
    Some(path_of_hex(token).ok_or(MALFORMED))
}

/// The endpoint a `host_serving` line names, read from its first token `endpoint_hex=` (the
/// path's platform bytes, or UTF-16 units of four digits on Windows, in lowercase hex). A second
/// token `engine_root_hex=` is checked the same way; the lossy tokens after are never read.
/// Input: one stderr line. Output: none for any other line, else the endpoint or the reason the
/// record is malformed.
pub fn endpoint_of(line: &str) -> Option<Result<PathBuf, &'static str>> {
    let record = line.strip_prefix("host_serving ")?;
    let mut tokens = record.split(' ');
    let endpoint = tokens
        .next()
        .and_then(|token| token.strip_prefix("endpoint_hex="))
        .and_then(path_of_hex);
    let Some(endpoint) = endpoint else {
        return Some(Err(MALFORMED));
    };
    if let Some(root) = tokens
        .next()
        .and_then(|token| token.strip_prefix("engine_root_hex="))
        && path_of_hex(root).is_none()
    {
        return Some(Err(MALFORMED));
    }
    Some(Ok(endpoint))
}

/// Stops the child it holds when dropped, so every error path after a spawn ends the host.
struct Pending(Option<Child>);

impl Pending {
    fn child(&mut self) -> &mut Child {
        self.0.as_mut().expect("a pending host holds its child")
    }

    fn release(mut self) -> Child {
        self.0.take().expect("a pending host holds its child")
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(child) = self.0.as_mut() {
            stop(child);
        }
    }
}

/// Where a host serves: the one this start made, or one that already ran.
#[derive(Debug, PartialEq, Eq)]
enum Served {
    Here(PathBuf),
    Elsewhere(PathBuf),
}

/// Reads host stderr lines from `heard` until one names the serving endpoint.
/// Input: the lines and the one deadline; a line received at or after it is not accepted.
/// Output: the absolute endpoint, or the refusal, which is the host's words for its owner where
/// it had some, or a timeout.
fn await_serving(heard: &mpsc::Receiver<String>, deadline: Instant) -> Result<Served, LinkError> {
    let mut said = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match heard.recv_timeout(left) {
            Ok(_) if Instant::now() >= deadline => {
                return Err(LinkError::TimedOut(said.join("\n")));
            }
            Ok(line) => {
                let (found, served): (_, fn(PathBuf) -> Served) = match endpoint_of(&line) {
                    Some(found) => (Some(found), Served::Here),
                    None => (running_of(&line), Served::Elsewhere),
                };
                match found {
                    Some(Ok(endpoint)) if endpoint.is_absolute() => return Ok(served(endpoint)),
                    Some(Ok(endpoint)) => {
                        return Err(LinkError::Refused(format!(
                            "host_endpoint_not_absolute {}",
                            endpoint.display()
                        )));
                    }
                    Some(Err(reason)) => {
                        return Err(LinkError::Refused(format!("{reason} {line}")));
                    }
                    None => said.push(line),
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let words = said.iter().find_map(|line| line.strip_prefix(SAYS));
                return Err(match words {
                    Some(words) => LinkError::Says(words.to_owned()),
                    None => LinkError::Refused(said.join("\n")),
                });
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(LinkError::TimedOut(said.join("\n")));
            }
        }
    }
}

/// The host the shell reaches: one it started, or one that already ran.
pub struct Sidecar {
    child: Option<Child>,
    endpoint: PathBuf,
    outlives: bool,
    words: mpsc::Receiver<String>,
}

impl Sidecar {
    /// Starts the host at `program` with the shell's own environment, or reaches the one that
    /// already serves, such as the login service's. On Unix the host started here outlives the
    /// shell, so agents keep running when the window closes; elsewhere it stops with the
    /// shell.
    /// Input: the host program. Output: the sidecar once a host serves, or why none does.
    pub fn start(program: &Path) -> Result<Self, LinkError> {
        Self::kept(Self::command(program))
    }

    /// [`Sidecar::start`] for a client run from a folder of the user's: the host runs in its
    /// own folder, so it holds nothing of the client's and looks nothing up there.
    fn start_apart(program: &Path) -> Result<Self, LinkError> {
        Self::kept(Self::apart(program))
    }

    fn apart(program: &Path) -> (Command, bool) {
        let (mut command, outlives) = Self::command(program);
        if let Some(folder) = program.parent() {
            command.current_dir(folder);
        }
        (command, outlives)
    }

    fn command(program: &Path) -> (Command, bool) {
        #[cfg(unix)]
        let command = (Self::background(program), true);
        #[cfg(not(unix))]
        let command = (Self::owned(program), false);
        command
    }

    fn kept((command, outlives): (Command, bool)) -> Result<Self, LinkError> {
        let mut sidecar = Self::launch(command)?;
        sidecar.outlives = outlives;
        Ok(sidecar)
    }

    /// The command that starts a host of its own process group, which no signal to the shell's
    /// group reaches. Input: the host program. Output: the command.
    #[cfg(unix)]
    fn background(program: &Path) -> Command {
        use std::os::unix::process::CommandExt as _;
        let mut host = Command::new(program);
        host.process_group(0).arg(BACKGROUND);
        host
    }

    /// The command that starts a host that stops when its stdin closes. Input: the host
    /// program. Output: the command.
    #[cfg(any(test, not(unix)))]
    fn owned(program: &Path) -> Command {
        let mut command = Command::new(program);
        command.arg(STOP_WITH_STDIN);
        command
    }

    /// Starts the host `command` names and waits for its serving line on stderr.
    /// Input: the command, whose stdio the sidecar sets. Output: the sidecar once the host
    /// serves, or the refusal the host printed, or a timeout.
    pub fn launch(command: Command) -> Result<Self, LinkError> {
        Self::launch_within(command, START_WAIT)
    }

    /// Starts the host `command` names and waits at most `wait` in all for its serving line.
    /// Input: the command and the one deadline for the whole start. Output: the sidecar once
    /// the host serves at an absolute endpoint, or the refusal, or a timeout. A host that is
    /// refused or timed out is stopped and reaped before this returns.
    fn launch_within(mut command: Command, wait: Duration) -> Result<Self, LinkError> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut pending = Pending(Some(command.spawn().map_err(LinkError::Spawn)?));
        let stderr = pending.child().stderr.take().expect("stderr was piped");
        let (lines, heard) = mpsc::channel();
        let (words, said) = mpsc::sync_channel(WORDS_MAX);
        std::thread::Builder::new()
            .name("host-stderr".to_owned())
            .spawn(move || {
                let mut starting = true;
                let mut reader = BufReader::new(stderr);
                let mut raw = Vec::new();
                loop {
                    raw.clear();
                    match reader.read_until(b'\n', &mut raw) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    if !starting && !raw.starts_with(SAYS.as_bytes()) {
                        continue;
                    }
                    let text = String::from_utf8_lossy(&raw);
                    let line = text.strip_suffix('\n').unwrap_or(&text);
                    let line = line.strip_suffix('\r').unwrap_or(line);
                    if let Some(said) = line.strip_prefix(SAYS) {
                        let _ = words.try_send(said.to_owned());
                    }
                    starting = starting && lines.send(line.to_owned()).is_ok();
                }
            })
            .map_err(LinkError::Spawn)?;
        let served = await_serving(&heard, Instant::now() + wait)?;
        let (child, endpoint) = match served {
            Served::Here(endpoint) => (Some(pending.release()), endpoint),
            Served::Elsewhere(endpoint) => (None, endpoint),
        };
        Ok(Self {
            child,
            endpoint,
            outlives: false,
            words: said,
        })
    }

    /// What the host this client started has said to its owner since the last call, never waiting
    /// for more. Output: the words of each line, none from a host that already ran.
    pub fn words(&self) -> Vec<String> {
        self.words.try_iter().collect()
    }

    /// Whether the started host has since ended.
    pub fn exited(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))))
    }

    /// Whether this client started the host, rather than reached one that already ran.
    pub(crate) fn is_ours(&self) -> bool {
        self.child.is_some()
    }

    /// Where the host serves. Output: the endpoint path.
    pub fn endpoint(&self) -> &Path {
        &self.endpoint
    }
}

/// Stops `child` and reaps it, whether or not it already exited.
fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// The most bytes of a start failure the page is told.
pub const FAILURE_BYTES_MAX: usize = 1_024;

/// What the shell knows of its host link: where the started host serves, or why none started.
pub enum Link {
    Serving(PathBuf),
    Failed(String),
}

fn clipped(reason: &str) -> String {
    let mut end = reason.len().min(FAILURE_BYTES_MAX);
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    reason[..end].to_owned()
}

/// Starts the host beside the shell and names the link, turning any start error into a failed
/// link so the shell can still open its window and say why.
/// Input: the shell executable as the OS reports it.
/// Output: the sidecar when the host serves, and the link: serving, or failed with the reason,
/// cut to [`FAILURE_BYTES_MAX`] bytes.
pub fn open(exe: io::Result<PathBuf>) -> (Option<Sidecar>, Link) {
    opened(exe, Sidecar::start)
}

fn opened(
    exe: io::Result<PathBuf>,
    start: fn(&Path) -> Result<Sidecar, LinkError>,
) -> (Option<Sidecar>, Link) {
    let started = exe
        .and_then(|exe| host_program_for(&exe))
        .map_err(|error| format!("host_program_unresolved {error}"))
        .and_then(|program| start(&program).map_err(|error| error.to_string()));
    match started {
        Ok(sidecar) => {
            let link = Link::Serving(sidecar.endpoint().to_path_buf());
            (Some(sidecar), link)
        }
        Err(reason) => (None, Link::Failed(clipped(&reason))),
    }
}

fn answers(endpoint: &Path) -> bool {
    crate::block_on(listener::connect(endpoint, ANSWER_STEP * 10)).is_ok()
}

/// The link of a client that starts a host only when none answers at `endpoint`: the one that
/// answers, else the one [`host_program_for`] names beside `exe`, waited for until it answers.
/// Clients that start at once end with one host, whose lock turns the others away before it
/// listens.
/// Inputs: the user's host endpoint and the client executable as the OS reports it.
/// Output: the sidecar when this call started a host or was turned away by one, and the link.
///
/// # Panics
///
/// When called from inside a runtime.
pub fn reach(endpoint: &Path, exe: io::Result<PathBuf>) -> (Option<Sidecar>, Link) {
    if answers(endpoint) {
        return (None, Link::Serving(endpoint.to_path_buf()));
    }
    let (sidecar, link) = opened(exe, Sidecar::start_apart);
    let Link::Serving(serving) = &link else {
        return (sidecar, link);
    };
    let deadline = Instant::now() + START_WAIT;
    while !answers(serving) {
        if Instant::now() >= deadline {
            return (None, Link::Failed("host_unanswered".to_owned()));
        }
        std::thread::sleep(ANSWER_STEP);
    }
    (sidecar, link)
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut().filter(|_| !self.outlives) {
            stop(child);
        }
    }
}

#[cfg(test)]
#[path = "sidecar_tests.rs"]
pub(crate) mod tests;
