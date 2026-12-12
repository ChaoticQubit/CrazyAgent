use std::fmt;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use bus_gateway::listener;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// How long a start waits for the host's serving line, far above any start the host makes.
const START_WAIT: Duration = Duration::from_secs(30);

/// How long one request waits to connect.
const CONNECT_WAIT: Duration = Duration::from_secs(2);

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

/// The endpoint a `host_serving` line names, without the Linux data-root tail.
/// Input: one stderr line. Output: the endpoint, or none for any other line.
pub fn endpoint_of(line: &str) -> Option<PathBuf> {
    let named = line.strip_prefix("host_serving ")?;
    let path = named
        .rsplit_once(" engine_root=")
        .map_or(named, |(path, _)| path);
    Some(PathBuf::from(path))
}

/// A running host daemon owned by the shell.
pub struct Sidecar {
    child: Child,
    endpoint: PathBuf,
}

impl Sidecar {
    /// Starts the host at `program` with the shell's own environment.
    /// Input: the host program. Output: the sidecar once the host serves, or why it did not.
    pub fn start(program: &Path) -> Result<Self, LinkError> {
        Self::launch(Command::new(program))
    }

    /// Starts the host `command` names and waits for its serving line on stderr.
    /// Input: the command, whose stdio the sidecar sets. Output: the sidecar once the host
    /// serves, or the refusal the host printed, or a timeout.
    pub fn launch(mut command: Command) -> Result<Self, LinkError> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(LinkError::Spawn)?;
        let stderr = child.stderr.take().expect("stderr was piped");
        let (lines, heard) = mpsc::channel();
        std::thread::spawn(move || {
            let mut forwarding = true;
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if forwarding && lines.send(line).is_err() {
                    forwarding = false;
                }
            }
        });
        let mut said = Vec::new();
        loop {
            match heard.recv_timeout(START_WAIT) {
                Ok(line) => match endpoint_of(&line) {
                    Some(endpoint) => {
                        assert!(
                            endpoint.is_absolute(),
                            "the host serves at an absolute path"
                        );
                        return Ok(Self { child, endpoint });
                    }
                    None => said.push(line),
                },
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = child.wait();
                    return Err(LinkError::Refused(said.join("\n")));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(LinkError::TimedOut(said.join("\n")));
                }
            }
        }
    }

    /// Where the host serves. Output: the endpoint path.
    pub fn endpoint(&self) -> &Path {
        &self.endpoint
    }
}

/// Sends one framed request to the host at `endpoint` and reads the reply to the close.
/// Input: where the host serves and the request body, at most the listener's frame bound.
/// Output: the reply bytes.
///
/// # Errors
///
/// When the body is too long, or the connect or the exchange fails.
pub async fn request_at(endpoint: &Path, body: &[u8]) -> io::Result<Vec<u8>> {
    let length = u32::try_from(body.len())
        .ok()
        .filter(|length| *length as usize <= listener::FRAME_BYTES_MAX)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "request_too_long"))?;
    let mut stream = listener::connect(endpoint, CONNECT_WAIT).await?;
    let mut frame = length.to_be_bytes().to_vec();
    frame.extend_from_slice(body);
    stream.write_all(&frame).await?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).await?;
    Ok(reply)
}

/// Whether the host at `endpoint` answers a hello over the link.
/// Input: where the host serves. Output: true when the exchange completes.
pub async fn connected(endpoint: &Path) -> bool {
    request_at(endpoint, b"{\"kind\":\"hello\"}").await.is_ok()
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::process::Command;
    use std::sync::OnceLock;

    fn block_on<T>(work: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(work)
    }

    fn host_binary() -> &'static Path {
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
                ])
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

    fn fixture_env(base: &Path) -> BTreeMap<&'static str, PathBuf> {
        BTreeMap::from([
            ("HOME", base.to_path_buf()),
            ("XDG_DATA_HOME", base.to_path_buf()),
            ("LOCALAPPDATA", base.to_path_buf()),
            ("CRAZYAGENT_HOME", base.join("legacy")),
        ])
    }

    fn host_over(base: &Path) -> Command {
        let mut command = Command::new(host_binary());
        command.envs(fixture_env(base));
        command
    }

    const STAND_IN_ENV: &str = "CRAZYAGENT_SHELL_STAND_IN";

    #[test]
    fn stand_in_host() {
        use std::io::Write;
        if std::env::var_os(STAND_IN_ENV).is_none() {
            return;
        }
        let mut err = io::stderr();
        let serving = std::env::temp_dir().join("host.sock");
        writeln!(err, "host_serving {}", serving.display()).unwrap();
        let filler = "x".repeat(100);
        for _ in 0..20_000 {
            if writeln!(err, "{filler}").is_err() {
                std::process::exit(3);
            }
        }
        std::process::exit(0);
    }

    #[test]
    fn the_sidecar_keeps_draining_the_hosts_stderr_for_its_life() {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "link::tests::stand_in_host", "--nocapture"])
            .env(STAND_IN_ENV, "1");
        let mut sidecar = Sidecar::launch(command).unwrap();
        let status = sidecar.child.wait().unwrap();
        assert_eq!(
            status.code(),
            Some(0),
            "the host's later stderr lines are read"
        );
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
        assert_eq!(
            block_on(request_at(sidecar.endpoint(), b"{\"kind\":\"hello\"}")).unwrap(),
            b""
        );
        assert!(block_on(connected(&endpoint)), "the link reports connected");
        drop(sidecar);
        assert!(!block_on(connected(&endpoint)), "the link reports the stop");
        let gone = block_on(listener::connect(&endpoint, Duration::from_secs(2)));
        assert!(gone.is_err(), "nothing answers once the sidecar is dropped");
        let again = Sidecar::launch(host_over(base.path())).unwrap();
        assert_eq!(again.endpoint(), endpoint);
    }

    #[test]
    fn a_second_sidecar_on_one_state_root_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let _first = Sidecar::launch(host_over(base.path())).unwrap();
        let Err(LinkError::Refused(text)) = Sidecar::launch(host_over(base.path())) else {
            panic!("a second host on one state root must be refused");
        };
        assert!(text.contains("host_already_running"), "{text}");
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

    #[test]
    fn the_endpoint_line_is_read_whole_and_the_linux_tail_is_cut() {
        assert_eq!(
            endpoint_of("host_serving /a b/Application Support/host.sock"),
            Some(PathBuf::from("/a b/Application Support/host.sock"))
        );
        assert_eq!(
            endpoint_of("host_serving /s/host.sock engine_root=/s"),
            Some(PathBuf::from("/s/host.sock"))
        );
        assert_eq!(endpoint_of("host_swept runs=0"), None);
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
}
