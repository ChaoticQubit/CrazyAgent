use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use kernel_processes::fd_wait::Unwaited;
use kernel_storage::questions::{ClosedBy, NewQuestion};
use sdk::Refusal;
use serde_json::Value;
use subtle::ConstantTimeEq;

use super::bundle::Entry;
use super::desk::{Desk, Outcome};
use tool::Step;

mod memory;
#[cfg(all(test, target_os = "macos"))]
mod tests;
pub(super) mod tool;

/// The variable a run's token is handed to its harness in.
pub(super) use kernel_exec_cap::ASK_TOKEN_ENV as TOKEN_ENV;

/// Where the sockets' folders are made: short enough for a socket path, and outside every
/// project and agent home.
const SOCKET_PARENT: &str = "/private/tmp";
const SOCKET_NAME: &str = "ask";

/// The words the harness runs as the tool's server: the token from its environment as the first
/// line, then its own input, to the socket the first argument names; the token is never an
/// argument. The input may be a socket, read only once select(2) finds it ready: macOS fails a
/// waiting read of a socket another program looked at while it was closed. `-T` keeps a variable
/// of the launch from giving perl code to run, `-C0` one from making its handles text.
const BRIDGE: &str = r#"{ printf '%s\n' "$CRAZYAGENT_ASK_KEY"; exec /usr/bin/perl -C0 -T -e 'vec(my $in = "", 0, 1) = 1; while (select(my $ready = $in, undef, undef, undef) > 0 and sysread(STDIN, my $bytes, 65536)) { for (my $at = 0; $at < length $bytes;) { $at += syswrite(STDOUT, $bytes, length($bytes) - $at, $at) || exit 1 } }'; } | exec /usr/bin/nc -U "$1""#;

/// The harness's own limit on one tool call: far past any wait for a person.
const CLAUDE_CALL_MS: u64 = 2_147_483_647;
const CODEX_CALL_SECONDS: u64 = 31_536_000;
const START_SECONDS: u64 = 60;

const LINE_BYTES_MAX: usize = 64 * 1024;
const OPEN_MAX: usize = 4;
const CONNECTIONS_MAX: u32 = 32;
const LINES_PER_WINDOW: u32 = 120;
const WINDOW: Duration = Duration::from_secs(60);
const ASKS_MAX: u32 = 32;
const TOKEN_TIME: Duration = Duration::from_secs(10);
const WRITE_TIME: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_millis(100);
const POLL_EVERY: Duration = Duration::from_millis(250);

/// What every connection of one run shares. The agent and the project are the host's, set
/// when the listener is made: nothing the connection says changes them.
struct Run {
    desk: Arc<dyn Desk>,
    agent: String,
    project: String,
    token: String,
    stop: AtomicBool,
    open: AtomicUsize,
    asked: AtomicU32,
    /// Held while the run has a question waiting.
    waiting: AtomicBool,
    /// The agent as the owner knows it, the host's own words.
    from: String,
    /// Whether the run has the `ask` tool.
    asks: bool,
    memory: Mutex<memory::Budget>,
}

/// The tool channel of one run: a Unix socket of its own, served until this is dropped, which
/// closes what the run still waits on.
pub(super) struct Channel {
    run: Arc<Run>,
    folder: PathBuf,
    accept: Option<JoinHandle<()>>,
}

impl Channel {
    /// Opens the channel of one run. Inputs: the desk, the agent, its project and its name,
    /// all the host's own, and whether it may ask. Output: the channel, listening, or the
    /// error making it.
    pub(super) fn open(
        desk: Arc<dyn Desk>,
        agent: &str,
        project: &str,
        from: &str,
        asks: bool,
    ) -> io::Result<Self> {
        let token = minted()?;
        let mut name = [0_u8; 8];
        getrandom::fill(&mut name).map_err(|_| io::ErrorKind::Other)?;
        let folder = Path::new(SOCKET_PARENT)
            .join(format!("crazyagent-ask-{:016x}", u64::from_ne_bytes(name)));
        std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
        let run = Arc::new(Run {
            desk,
            agent: agent.to_owned(),
            project: project.to_owned(),
            token,
            stop: AtomicBool::new(false),
            open: AtomicUsize::new(0),
            asked: AtomicU32::new(0),
            waiting: AtomicBool::new(false),
            from: from.to_owned(),
            asks,
            memory: Mutex::new(memory::Budget::new(Instant::now())),
        });
        let mut channel = Self {
            run,
            folder,
            accept: None,
        };
        let listener = UnixListener::bind(channel.socket())?;
        std::fs::set_permissions(channel.socket(), std::fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let served = Arc::clone(&channel.run);
        channel.accept = Some(
            std::thread::Builder::new()
                .name("ask-channel".into())
                .spawn(move || accept(&listener, &served))?,
        );
        Ok(channel)
    }

    /// The socket the run's sandbox is opened for.
    pub(super) fn socket(&self) -> PathBuf {
        self.folder.join(SOCKET_NAME)
    }

    /// The token the run's harness is handed in [`TOKEN_ENV`].
    pub(super) fn token(&self) -> &str {
        &self.run.token
    }

    /// The server as a launch's first entry. Output: it, the run's token named and
    /// never written.
    pub(super) fn server(&self) -> Entry {
        let socket = self.socket().display().to_string();
        Entry {
            name: tool::SERVER_NAME.to_owned(),
            tools: [
                self.run.asks.then_some(tool::ASK_TOOL),
                Some(memory::REMEMBER_TOOL),
                Some(memory::RECALL_TOOL),
            ]
            .into_iter()
            .flatten()
            .map(str::to_owned)
            .collect(),
            claude: claude_server(&socket),
            codex: codex_server(&socket),
        }
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.run.stop.store(true, Ordering::SeqCst);
        self.accept.take().into_iter().for_each(|listening| {
            let _ = listening.join();
        });
        let ended = self.run.desk.end(Some(&self.run.agent));
        let _ = ended.inspect_err(|refusal| report("agents_questions_unclosed", refusal));
        let _ = std::fs::remove_file(self.socket());
        let _ = std::fs::remove_dir(&self.folder);
    }
}

/// A run's own token: 32 bytes of the OS's randomness in hex. It has no relay token's
/// shape, so neither is ever taken for the other. Output: it, or the error.
fn minted() -> io::Result<String> {
    let mut random = [0_u8; 32];
    getrandom::fill(&mut random).map_err(|_| io::Error::from(io::ErrorKind::Other))?;
    let mut token = String::with_capacity(2 * random.len());
    for byte in random {
        write!(token, "{byte:02x}").map_err(io::Error::other)?;
    }
    Ok(token)
}

fn claude_server(socket: &str) -> Value {
    serde_json::json!({
        "command": "/bin/sh",
        "args": ["-c", BRIDGE, "sh", socket],
        "env": { TOKEN_ENV: format!("${{{TOKEN_ENV}}}") },
        "alwaysLoad": true,
        "timeout": CLAUDE_CALL_MS,
    })
}

/// The server's Codex lines. `-p` keeps a variable a project's settings add to the server
/// from giving the shell a function or a startup file.
fn codex_server(socket: &str) -> String {
    let text = super::briefed::toml_text;
    format!(
        "command = \"/bin/sh\"\nargs = [\"-p\", \"-c\", {}, \"sh\", {}]\nenv_vars = [\"{TOKEN_ENV}\"]\nstartup_timeout_sec = {START_SECONDS}\ntool_timeout_sec = {CODEX_CALL_SECONDS}\n",
        text(BRIDGE),
        text(socket),
    )
}

fn accept(listener: &UnixListener, run: &Arc<Run>) {
    let mut taken = 0;
    let mut served: Vec<JoinHandle<()>> = Vec::new();
    while !run.stop.load(Ordering::SeqCst) {
        let Ok((stream, _)) = listener.accept() else {
            std::thread::sleep(TICK);
            continue;
        };
        served.retain(|thread| !thread.is_finished());
        if taken >= CONNECTIONS_MAX || run.open.load(Ordering::SeqCst) >= OPEN_MAX {
            continue;
        }
        taken += 1;
        run.open.fetch_add(1, Ordering::SeqCst);
        let held = Arc::clone(run);
        let started = std::thread::Builder::new()
            .name("ask-connection".into())
            .spawn(move || {
                Connection::new(&held).serve(stream);
                held.open.fetch_sub(1, Ordering::SeqCst);
            });
        match started {
            Ok(thread) => served.push(thread),
            Err(_) => {
                run.open.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }
    for thread in served {
        let _ = thread.join();
    }
}

struct Connection<'r> {
    run: &'r Run,
    /// Whether the first line was the run's token.
    proven: bool,
    /// The call held open and the number of its question.
    held: Option<(Value, u64)>,
}

impl<'r> Connection<'r> {
    fn new(run: &'r Run) -> Self {
        Self {
            run,
            proven: false,
            held: None,
        }
    }

    /// Serves one connection until it closes, breaks a bound or the run ends. A call still
    /// held is then answered as closed when the run ends, and its question closed.
    fn serve(mut self, stream: UnixStream) {
        if stream.set_read_timeout(Some(TICK)).is_err()
            || stream.set_write_timeout(Some(WRITE_TIME)).is_err()
        {
            return;
        }
        let Ok(mut reading) = Unwaited::new(&stream, TICK) else {
            return;
        };
        let Ok(mut stream) = Unwaited::new(&stream, WRITE_TIME) else {
            return;
        };
        let opened = Instant::now();
        let (mut window, mut lines) = (Instant::now(), 0_u32);
        let mut polled = Instant::now();
        let mut pending: Vec<u8> = Vec::new();
        let mut chunk = [0_u8; 4096];
        'served: while !self.run.stop.load(Ordering::SeqCst) {
            match reading.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => pending.extend_from_slice(&chunk[..read]),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => break,
            }
            while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = pending.drain(..=end).collect();
                if window.elapsed() >= WINDOW {
                    (window, lines) = (Instant::now(), 0);
                }
                lines += 1;
                if lines > LINES_PER_WINDOW || line.len() > LINE_BYTES_MAX {
                    break 'served;
                }
                if !self.line(&line[..end], &mut stream) {
                    break 'served;
                }
            }
            if pending.len() > LINE_BYTES_MAX || (!self.proven && opened.elapsed() > TOKEN_TIME) {
                break;
            }
            if polled.elapsed() >= POLL_EVERY {
                polled = Instant::now();
                if !self.settle(&mut stream) {
                    break;
                }
            }
        }
        if let Some((call, question)) = self.held.take() {
            if self.run.stop.load(Ordering::SeqCst) {
                let _ = send(&mut stream, &tool::settled(&call, question, None));
            }
            self.close(question, ClosedBy::RunEnded);
        }
    }

    /// Takes one line. Output: whether the connection goes on.
    fn line(&mut self, line: &[u8], stream: &mut impl Write) -> bool {
        if !self.proven {
            self.proven = bool::from(self.run.token.as_bytes().ct_eq(line));
            return self.proven;
        }
        let Ok(request @ Value::Object(_)) = serde_json::from_slice(line) else {
            return false;
        };
        let number = self.run.asked.load(Ordering::SeqCst);
        let key = format!("call-{number}");
        match tool::step(&request, &self.run.project, key, self.run.asks) {
            Step::Reply(reply) => send(stream, &reply),
            Step::Ask(call, question) => match self.ask(&question) {
                Ok(number) => {
                    self.held = Some((call, number));
                    true
                }
                Err(words) => send(stream, &tool::refused(&call, words)),
            },
            Step::Cancel(cancelled) => {
                if let Some((_, question)) = self.held.take_if(|(call, _)| *call == cancelled) {
                    self.close(question, ClosedBy::Asker);
                }
                true
            }
            Step::Memory(call, asked) => send(stream, &self.remembered(&call, &asked)),
            Step::Nothing => true,
        }
    }

    /// Carries out a memory call within the run's bounds. Inputs: the call's id and the
    /// call. Output: the reply.
    fn remembered(&self, id: &Value, call: &memory::Call) -> Value {
        let budget = &self.run.memory;
        let taken = budget
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take(call, Instant::now());
        let done = taken.and_then(|()| {
            let desk = self.run.desk.as_ref();
            memory::run(desk, &self.run.project, &self.run.from, call)
        });
        match done {
            Ok(data) => tool::said(id, &data),
            Err(words) => tool::refused(id, words),
        }
    }

    /// Logs a question within the run's bounds. Output: its number, or the words the call is
    /// refused with.
    fn ask(&mut self, question: &NewQuestion) -> Result<u64, &'static str> {
        if self.run.waiting.swap(true, Ordering::SeqCst) {
            return Err(tool::ASK_WAITING);
        }
        let asked = if self.run.asked.fetch_add(1, Ordering::SeqCst) >= ASKS_MAX {
            Err(tool::ASKS_FULL)
        } else {
            self.run
                .desk
                .ask(&self.run.agent, question)
                .map_err(|refusal| match refusal {
                    Refusal::Rejected { code }
                        if code == "questions_asker_full" || code == "questions_full" =>
                    {
                        tool::ASKS_FULL
                    }
                    _ => tool::ASK_INVALID,
                })
        };
        if asked.is_err() {
            self.run.waiting.store(false, Ordering::SeqCst);
        }
        asked
    }

    /// Answers the held call once its question is settled. Output: whether the connection
    /// goes on.
    fn settle(&mut self, stream: &mut impl Write) -> bool {
        let Some((call, question)) = &self.held else {
            return true;
        };
        match self.run.desk.outcome(*question) {
            Ok(Outcome::Waiting) | Err(_) => true,
            Ok(outcome) => {
                let reply = tool::settled(call, *question, Some(outcome));
                self.held = None;
                self.run.waiting.store(false, Ordering::SeqCst);
                send(stream, &reply)
            }
        }
    }

    fn close(&self, question: u64, by: ClosedBy) {
        if let Err(refusal) = self.run.desk.close(question, by) {
            report("agents_questions_unclosed", &refusal);
        }
        self.run.waiting.store(false, Ordering::SeqCst);
    }
}

fn send(stream: &mut impl Write, reply: &Value) -> bool {
    let mut line = reply.to_string().into_bytes();
    line.push(b'\n');
    stream.write_all(&line).is_ok()
}

fn report(code: &str, refusal: &Refusal) {
    eprintln!("{code} {refusal:?}");
}
