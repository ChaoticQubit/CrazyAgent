use std::fmt;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long a start waits for the host's serving line, far above any start the host makes.
const START_WAIT: Duration = Duration::from_secs(30);

/// The host argument that ends it when its stdin closes.
#[cfg(any(test, not(unix)))]
const STOP_WITH_STDIN: &str = "--stop-with-stdin";

/// Why a sidecar did not come up.
#[derive(Debug)]
pub enum LinkError {
    Spawn(io::Error),
    Refused(String),
    TimedOut(String),
}

impl std::error::Error for LinkError {}

impl fmt::Display for LinkError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(error) => write!(out, "host_spawn_failed {error}"),
            Self::Refused(text) => write!(out, "host_exited {text}"),
            Self::TimedOut(text) => write!(out, "host_start_timed_out {text}"),
        }
    }
}

/// The host argument that starts it to outlive the shell, so agents keep running when the
/// window closes.
#[cfg(unix)]
const BACKGROUND: &str = "--background";

/// The host program's path beside the running shell executable.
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
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes_of_hex(
        text,
    )?)))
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
/// Output: the absolute endpoint, or the refusal, or a timeout.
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
                return Err(LinkError::Refused(said.join("\n")));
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
}

impl Sidecar {
    /// Starts the host at `program` with the shell's own environment, or reaches the one that
    /// already serves, such as the login service's. On Unix the host started here outlives the
    /// shell, so agents keep running when the window closes; elsewhere it stops with the
    /// shell.
    /// Input: the host program. Output: the sidecar once a host serves, or why none does.
    pub fn start(program: &Path) -> Result<Self, LinkError> {
        #[cfg(unix)]
        let (command, outlives) = (Self::background(program), true);
        #[cfg(not(unix))]
        let (command, outlives) = (Self::owned(program), false);
        let mut sidecar = Self::launch(command)?;
        sidecar.outlives = outlives;
        Ok(sidecar)
    }

    /// The command that starts a host of its own process group, which no signal to the shell's
    /// group reaches. Input: the host program. Output: the command.
    #[cfg(unix)]
    fn background(program: &Path) -> Command {
        let mut command = Command::new(program);
        command.arg(BACKGROUND);
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command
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
        std::thread::Builder::new()
            .name("host-stderr".to_owned())
            .spawn(move || {
                let mut forwarding = true;
                let mut reader = BufReader::new(stderr);
                let mut raw = Vec::new();
                loop {
                    raw.clear();
                    match reader.read_until(b'\n', &mut raw) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    if forwarding {
                        let text = String::from_utf8_lossy(&raw);
                        let line = text.strip_suffix('\n').unwrap_or(&text);
                        let line = line.strip_suffix('\r').unwrap_or(line);
                        forwarding = lines.send(line.to_owned()).is_ok();
                    }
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
        })
    }

    /// Whether the started host has since ended.
    pub fn exited(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))))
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
    let started = exe
        .and_then(|exe| host_program_for(&exe))
        .map_err(|error| format!("host_program_unresolved {error}"))
        .and_then(|program| Sidecar::start(&program).map_err(|error| error.to_string()));
    match started {
        Ok(sidecar) => {
            let link = Link::Serving(sidecar.endpoint().to_path_buf());
            (Some(sidecar), link)
        }
        Err(reason) => (None, Link::Failed(clipped(&reason))),
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut().filter(|_| !self.outlives) {
            stop(child);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[cfg(unix)]
    use host_client::session::{Phase, Session, State, Timing};
    use std::collections::BTreeMap;
    use std::process::Command;
    use std::sync::OnceLock;

    pub(crate) fn block_on<T>(work: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(work)
    }

    /// Cargo's target folder, the one above this test binary that holds `CACHEDIR.TAG`.
    fn target_root() -> PathBuf {
        std::env::current_exe()
            .unwrap()
            .ancestors()
            .find(|folder| folder.join("CACHEDIR.TAG").is_file())
            .expect("the test binary lies under cargo's target folder")
            .to_path_buf()
    }

    /// The real host binary, built once per process into a target folder of its own, so the
    /// build never replaces a binary another test of the same run is starting.
    pub(crate) fn host_binary() -> &'static Path {
        static BUILT: OnceLock<PathBuf> = OnceLock::new();
        BUILT.get_or_init(|| {
            let cargo = std::env::var_os("CARGO").expect("cargo sets CARGO for a test");
            let built = Command::new(cargo)
                .args([
                    "build",
                    "-p",
                    "crazyagent-host",
                    "--bin",
                    "crazyagent-host",
                    "--locked",
                    "--message-format=json-render-diagnostics",
                    "--target-dir",
                ])
                .arg(target_root().join("host-under-test"))
                .stderr(Stdio::inherit())
                .output()
                .unwrap();
            assert!(built.status.success(), "the host binary builds");
            let program = String::from_utf8(built.stdout)
                .unwrap()
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .filter(|message| message["target"]["name"] == "crazyagent-host")
                .find_map(|message| message["executable"].as_str().map(PathBuf::from))
                .expect("cargo reports the host executable");
            assert!(
                program.is_file(),
                "the host binary is at {}",
                program.display()
            );
            program
        })
    }

    pub(crate) fn fixture_env(base: &Path) -> BTreeMap<&'static str, PathBuf> {
        BTreeMap::from([
            ("HOME", base.to_path_buf()),
            ("XDG_DATA_HOME", base.to_path_buf()),
            ("LOCALAPPDATA", base.to_path_buf()),
            ("CRAZYAGENT_HOME", base.join("legacy")),
        ])
    }

    pub(crate) fn host_over(base: &Path) -> Command {
        let mut command = Command::new(host_binary());
        command.envs(fixture_env(base));
        command
    }

    const STAND_IN_ENV: &str = "CRAZYAGENT_SHELL_STAND_IN";

    fn stand_in(mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "link::tests::stand_in_host", "--nocapture"])
            .env(STAND_IN_ENV, mode);
        command
    }

    #[cfg(unix)]
    fn hex_of(path: &Path) -> String {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str()
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    #[cfg(windows)]
    fn hex_of(path: &Path) -> String {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str()
            .encode_wide()
            .map(|unit| format!("{unit:04x}"))
            .collect()
    }

    fn record_of(path: &Path) -> String {
        format!(
            "host_serving endpoint_hex={} engine_root_hex={} endpoint={} engine_root={}",
            hex_of(path),
            hex_of(path),
            path.display(),
            path.display()
        )
    }

    fn serving_line() -> String {
        record_of(&std::env::temp_dir().join("host.sock"))
    }

    #[test]
    fn stand_in_host() {
        use std::io::Write;
        let Some(mode) = std::env::var_os(STAND_IN_ENV) else {
            return;
        };
        let mut err = io::stderr();
        match mode.to_str().unwrap() {
            "drain" => {
                writeln!(err, "{}", serving_line()).unwrap();
                let filler = "x".repeat(100);
                for _ in 0..20_000 {
                    if writeln!(err, "{filler}").is_err() {
                        std::process::exit(3);
                    }
                }
                std::process::exit(0);
            }
            "relative" => {
                writeln!(err, "{}", record_of(Path::new("relative.sock"))).unwrap();
                loop {
                    std::thread::park();
                }
            }
            "non_utf8" => {
                err.write_all(b"noise \xff\xfe bytes\n").unwrap();
                writeln!(err, "{}", serving_line()).unwrap();
                std::process::exit(0);
            }
            "paced" => {
                let (_held, never) = mpsc::channel::<()>();
                for step in 0..5 {
                    writeln!(err, "starting {step}").unwrap();
                    let _ = never.recv_timeout(Duration::from_millis(150));
                }
                writeln!(err, "{}", serving_line()).unwrap();
                loop {
                    std::thread::park();
                }
            }
            other => panic!("unknown stand-in mode {other}"),
        }
    }

    #[test]
    fn the_sidecar_keeps_draining_the_hosts_stderr_for_its_life() {
        let mut sidecar = Sidecar::launch(stand_in("drain")).unwrap();
        let status = sidecar.child.as_mut().unwrap().wait().unwrap();
        assert_eq!(
            status.code(),
            Some(0),
            "the host's later stderr lines are read"
        );
    }

    #[test]
    fn a_non_utf8_stderr_line_does_not_end_the_reader() {
        let sidecar = Sidecar::launch(stand_in("non_utf8")).unwrap();
        assert!(sidecar.endpoint().is_absolute());
    }

    #[test]
    fn a_relative_endpoint_is_refused_and_the_host_is_stopped() {
        let Err(LinkError::Refused(text)) = Sidecar::launch(stand_in("relative")) else {
            panic!("a relative endpoint must be refused");
        };
        assert!(text.contains("relative.sock"), "{text}");
    }

    #[test]
    fn one_deadline_covers_every_stderr_line_of_a_start() {
        let started = Instant::now();
        let outcome = Sidecar::launch_within(stand_in("paced"), Duration::from_millis(400));
        assert!(
            matches!(outcome, Err(LinkError::TimedOut(_))),
            "a host serving after the deadline times out even while it keeps writing"
        );
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[test]
    fn a_host_that_closes_stderr_but_keeps_running_does_not_hang_the_start() {
        let (done, outcome) = mpsc::channel();
        std::thread::spawn(move || {
            let mut command = Command::new("sh");
            command.args(["-c", "exec 2>&-; exec tail -f /dev/null"]);
            let _ = done.send(Sidecar::launch(command).map(|_| ()));
        });
        let result = outcome
            .recv_timeout(Duration::from_secs(20))
            .expect("the start returns once stderr closes");
        assert!(matches!(result, Err(LinkError::Refused(_))));
    }

    #[test]
    fn the_host_is_found_beside_the_resolved_shell() {
        let real = tempfile::tempdir().unwrap();
        let exe = real.path().join("shell");
        std::fs::write(&exe, b"").unwrap();
        let resolved = real.path().canonicalize().unwrap();
        assert_eq!(
            host_program_for(&exe).unwrap().parent(),
            Some(resolved.as_path())
        );
        assert!(host_program_for(&real.path().join("absent")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_launch_finds_the_host_beside_the_target() {
        let real = tempfile::tempdir().unwrap();
        let links = tempfile::tempdir().unwrap();
        let exe = real.path().join("shell");
        std::fs::write(&exe, b"").unwrap();
        let link = links.path().join("shell");
        std::os::unix::fs::symlink(&exe, &link).unwrap();
        let resolved = real.path().canonicalize().unwrap();
        assert_eq!(
            host_program_for(&link).unwrap().parent(),
            Some(resolved.as_path())
        );
    }

    #[test]
    fn the_host_comes_up_with_the_sidecar_and_stops_with_it() {
        let base = tempfile::tempdir().unwrap();
        let sidecar = Sidecar::launch(host_over(base.path())).unwrap();
        let endpoint = sidecar.endpoint().to_path_buf();
        #[cfg(unix)]
        assert!(endpoint.exists(), "the host's socket exists once it serves");
        assert!(
            endpoint.with_file_name("host.lock").is_file(),
            "the host's single-instance lock file exists"
        );
        drop(sidecar);
        let gone = block_on(bus_gateway::listener::connect(
            &endpoint,
            Duration::from_secs(2),
        ));
        assert!(gone.is_err(), "nothing answers once the sidecar is dropped");
        let again = Sidecar::launch(host_over(base.path())).unwrap();
        assert_eq!(again.endpoint(), endpoint);
    }

    #[cfg(unix)]
    #[test]
    fn the_shell_connects_with_the_desktop_capability() {
        let base = tempfile::tempdir().unwrap();
        let sidecar = Sidecar::launch(host_over(base.path())).unwrap();
        let session = Session::new(
            Ok(sidecar.endpoint().to_path_buf()),
            Box::new(|| false),
            Timing::default(),
        );
        block_on(async {
            assert_eq!(session.status().await["state"], "connected");
            let input = serde_json::json!({});
            let answer = session
                .call("keys-help", Phase::Render, "workflow.runs", &input)
                .await;
            assert!(answer["reply"]["refused"].is_object(), "{answer}");
            assert_eq!(session.state(), State::Connected);
        });
    }

    #[test]
    fn the_host_helper_builds_apart_from_the_binaries_under_test() {
        let shared = target_root().join("debug");
        assert!(
            !host_binary().starts_with(shared),
            "{}",
            host_binary().display()
        );
    }

    #[test]
    fn a_host_whose_owner_dies_stops_and_leaves_its_state_root_free() {
        let base = tempfile::tempdir().unwrap();
        let mut command = Sidecar::owned(host_binary());
        command.envs(fixture_env(base.path()));
        let mut orphan = Sidecar::launch(command).unwrap();
        let capability = orphan.endpoint().with_file_name("owner-desktop.cap");
        assert!(capability.is_file());
        assert!(!orphan.exited(), "a held stdin keeps the host running");
        let child = orphan.child.as_mut().unwrap();
        drop(child.stdin.take().expect("the sidecar pipes stdin"));
        let status = child.wait().unwrap();
        assert_eq!(
            status.code(),
            Some(1),
            "the host ends itself with its stdin"
        );
        assert!(!capability.exists(), "the host unlinks what it made");
        let mut command = Sidecar::owned(host_binary());
        command.envs(fixture_env(base.path()));
        Sidecar::launch(command).expect("the next shell starts its own host");
    }

    #[test]
    fn a_second_sidecar_reaches_the_host_that_already_runs() {
        let base = tempfile::tempdir().unwrap();
        let first = Sidecar::launch(host_over(base.path())).unwrap();
        let mut second = Sidecar::launch(host_over(base.path())).unwrap();
        assert_eq!(second.endpoint(), first.endpoint());
        assert!(second.child.is_none() && !second.exited());
    }

    #[cfg(unix)]
    #[test]
    fn a_background_host_outlives_its_sidecar_and_logs_to_its_state_root() {
        let base = tempfile::tempdir().unwrap();
        let mut command = Sidecar::background(host_binary());
        command.envs(fixture_env(base.path()));
        let mut first = Sidecar::launch(command).unwrap();
        first.outlives = true;
        let pid = first.child.as_ref().unwrap().id().to_string();
        let endpoint = first.endpoint().to_path_buf();
        drop(first);
        let again = Sidecar::launch(host_over(base.path())).unwrap();
        let reached = again.child.is_none() && again.endpoint() == endpoint;
        let log = endpoint.parent().unwrap().join("host.log");
        let logged = log.is_file();
        let ended = Command::new("kill").arg(&pid).status().unwrap();
        assert!(ended.success() && reached && logged, "{reached} {logged}");
    }

    #[cfg(unix)]
    #[test]
    fn a_host_with_no_home_is_reported_with_its_reason() {
        let mut command = Command::new(host_binary());
        command.env_clear();
        let Err(LinkError::Refused(text)) = Sidecar::launch(command) else {
            panic!("a host with no base must exit");
        };
        assert!(text.contains("layout_base_missing"), "{text}");
    }

    #[test]
    fn a_missing_program_is_a_spawn_error() {
        let gone = Path::new("no-such-dir").join("crazyagent-host");
        assert!(matches!(Sidecar::start(&gone), Err(LinkError::Spawn(_))));
    }

    fn endpoint_in(line: &str) -> PathBuf {
        endpoint_of(line).unwrap().unwrap()
    }

    #[test]
    fn a_record_round_trips_paths_that_text_cannot_split() {
        let marker = Path::new("/data/ engine_root=/x/host.sock");
        let spaced = Path::new("/a b/Application Support/host.sock");
        for path in [marker, spaced] {
            assert_eq!(endpoint_in(&record_of(path)), path);
        }
        assert!(endpoint_of("host_swept runs=0").is_none());
    }

    #[test]
    fn only_the_hex_tokens_are_read() {
        let path = std::env::temp_dir().join("host.sock");
        let hex = hex_of(&path);
        let line = format!("host_serving endpoint_hex={hex} endpoint=/lies engine_root=/lies");
        assert_eq!(endpoint_in(&line), path);
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_path_round_trips_exactly() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/data/\xff\xfe/host.sock"));
        assert_eq!(endpoint_in(&record_of(path)), path);
    }

    #[cfg(windows)]
    #[test]
    fn a_lone_surrogate_round_trips_exactly() {
        use std::os::windows::ffi::OsStringExt;
        let name = std::ffi::OsString::from_wide(&[0x43, 0x3a, 0x5c, 0xd800, 0x5c, 0x68]);
        let path = PathBuf::from(name);
        assert_eq!(endpoint_in(&record_of(&path)), path);
    }

    #[test]
    fn a_malformed_record_is_refused() {
        for line in [
            "host_serving ",
            "host_serving /plain/host.sock",
            "host_serving endpoint_hex=",
            "host_serving endpoint_hex=abc",
            "host_serving endpoint_hex=zz",
            "host_serving endpoint_hex=2F61",
            "host_serving endpoint_hex=2f61 engine_root_hex=",
            "host_serving endpoint_hex=2f61 engine_root_hex=0",
            "host_serving engine_root_hex=2f61 endpoint_hex=2f61",
        ] {
            assert!(endpoint_of(line).unwrap().is_err(), "{line}");
        }
    }

    #[test]
    fn a_malformed_record_ends_the_start() {
        let (lines, heard) = mpsc::channel();
        lines
            .send("host_serving endpoint_hex=zz".to_owned())
            .unwrap();
        let outcome = await_serving(&heard, Instant::now() + Duration::from_secs(5));
        let Err(LinkError::Refused(text)) = outcome else {
            panic!("a malformed record must be refused");
        };
        assert!(text.contains(MALFORMED), "{text}");
    }

    #[test]
    fn a_serving_line_after_the_deadline_is_not_accepted() {
        let (lines, heard) = mpsc::channel();
        for step in 0..50 {
            lines.send(format!("starting {step}")).unwrap();
        }
        lines.send(serving_line()).unwrap();
        let outcome = await_serving(&heard, Instant::now());
        assert!(
            matches!(outcome, Err(LinkError::TimedOut(_))),
            "{outcome:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_pending_host_is_stopped_when_dropped() {
        use std::io::Read;
        let mut command = Command::new("tail");
        command.args(["-f", "/dev/null"]).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut out = child.stdout.take().unwrap();
        drop(Pending(Some(child)));
        let mut rest = Vec::new();
        out.read_to_end(&mut rest).unwrap();
    }

    #[test]
    fn the_host_program_sits_beside_the_shell() {
        let program = host_program_beside(Path::new("/x/shell"));
        assert_eq!(program.parent(), Some(Path::new("/x")));
        assert_eq!(
            program.file_name().unwrap().to_string_lossy(),
            format!("crazyagent-host{}", std::env::consts::EXE_SUFFIX)
        );
    }

    fn failure_of(link: Link) -> String {
        match link {
            Link::Failed(reason) => reason,
            Link::Serving(endpoint) => panic!("serving at {}", endpoint.display()),
        }
    }

    #[test]
    fn a_start_error_becomes_a_failed_status_with_its_reason() {
        let base = tempfile::tempdir().unwrap();
        let exe = base.path().join("shell");
        std::fs::write(&exe, b"").unwrap();
        let (sidecar, link) = open(Ok(exe));
        assert!(sidecar.is_none());
        let reason = failure_of(link);
        assert!(reason.starts_with("host_spawn_failed"), "{reason}");
    }

    #[test]
    fn an_unresolvable_shell_path_becomes_a_failed_status() {
        let (sidecar, link) = open(Err(io::Error::other("no exe")));
        assert!(sidecar.is_none());
        assert_eq!(failure_of(link), "host_program_unresolved no exe");
        let gone = tempfile::tempdir().unwrap().path().join("absent");
        let (_, link) = open(Ok(gone));
        let reason = failure_of(link);
        assert!(reason.starts_with("host_program_unresolved"), "{reason}");
    }

    #[cfg(unix)]
    #[test]
    fn a_host_that_exits_at_once_becomes_a_failed_status_with_what_it_said() {
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().unwrap();
        let exe = base.path().join("shell");
        std::fs::write(&exe, b"").unwrap();
        let host = host_program_beside(&exe.canonicalize().unwrap());
        std::fs::write(&host, "#!/bin/sh\necho host_already_running >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&host, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (sidecar, link) = open(Ok(exe));
        assert!(sidecar.is_none());
        let reason = failure_of(link);
        assert!(reason.contains("host_already_running"), "{reason}");
    }

    #[test]
    fn a_failure_reason_is_cut_to_the_bound_on_a_character_edge() {
        let long = "é".repeat(FAILURE_BYTES_MAX);
        let cut = clipped(&long);
        assert!(cut.len() <= FAILURE_BYTES_MAX);
        assert!(long.starts_with(&cut));
        assert_eq!(clipped("short"), "short");
    }
}
