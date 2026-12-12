use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use bus_gateway::listener;
use host::daemon::ENDPOINT_NAME;
use kernel_common::names::ENGINE_DATABASE;
use kernel_processes::{host_root, spawn_gate};

/// The host's usage line, which both the help form and a usage error print.
const USAGE: &str = "usage: crazyagent-host";

/// How long a row waits for a line of a child's stderr or for the end of a stream, far above
/// any limit a start sets.
const WAIT: Duration = Duration::from_secs(30);

/// The leaf of the 2.4.4 root the rows point `CRAZYAGENT_HOME` at: beside the fixture base's
/// vendor folder, so it is never the state root and never holds it.
const LEGACY_LEAF: &str = "legacy";

/// What one entry of a watched folder is compared by: its length, its bytes and when it was
/// last written.
type Entry = (u64, Vec<u8>, SystemTime);

/// A fresh temp folder spelled as the OS names it, so a Windows base is never an 8.3 name and
/// a macOS base never a link, and the path the host prints compares equal to the row's own.
/// No input. Output: the folder, which removes itself on drop, and the base inside it.
fn fixture_base() -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let full = fs::canonicalize(folder.path()).unwrap();
    let base = match full.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(plain) => PathBuf::from(plain),
        None => full,
    };
    (folder, base)
}

/// Every variable a host reads its layout from, overridden: the base of each platform and the
/// 2.4.4 override beside it, so this machine's own state root never reaches the child.
/// Input: the base. Output: the variables.
fn fixture_env(base: &Path) -> BTreeMap<&'static str, PathBuf> {
    BTreeMap::from([
        ("HOME", base.to_path_buf()),
        ("XDG_DATA_HOME", base.to_path_buf()),
        ("LOCALAPPDATA", base.to_path_buf()),
        ("CRAZYAGENT_HOME", base.join(LEGACY_LEAF)),
    ])
}

/// Where a host over a fixture base keeps its state, resolved by the kernel rule the host
/// itself reads, so no row spells a per-platform path. Input: the base. Output: the state root.
fn state_root(base: &Path) -> PathBuf {
    let vars = fixture_env(base);
    host_root::host_data_root_from(|name| {
        vars.get(name).map(|path| path.as_os_str().to_os_string())
    })
    .expect("the fixture base names a state root")
}

/// The binary over a fixture base, with its arguments, no stdin and the layout variables set;
/// the caller chooses what its output goes to. Inputs: the base and the arguments.
/// Output: the command.
fn host_command(base: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_crazyagent-host"));
    command.args(args).stdin(Stdio::null());
    for (name, value) in fixture_env(base) {
        command.env(name, value);
    }
    command
}

/// Runs the binary to its end and collects what it wrote.
/// Inputs: the base and the arguments. Output: the status, stdout and stderr.
fn ran(base: &Path, args: &[&str]) -> Output {
    let mut command = host_command(base, args);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    spawn_gate::output(&mut command).unwrap()
}

/// A started host: the child and the lines of its stderr, read by a thread so a row waits on
/// one line with a bound instead of on the child.
struct Host {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Host {
    /// Starts the binary over a fixture base. Input: the base. Output: the started host.
    fn start(base: &Path) -> Host {
        let mut command = host_command(base, &[]);
        command.stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = spawn_gate::spawn(&mut command).unwrap();
        let errors = child.stderr.take().expect("the child's stderr is piped");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in io::BufRead::lines(io::BufReader::new(errors)) {
                let Ok(line) = line else { return };
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        Host { child, lines }
    }

    /// The process id the host's run names carry. Output: the id.
    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// The host's serving line, waited for within [`WAIT`]; a host that ends or stalls before
    /// it fails the row. Output: the endpoint path it printed and the whole line.
    fn serving(&mut self) -> (PathBuf, String) {
        let line = loop {
            match self.lines.recv_timeout(WAIT) {
                Ok(line) if line.starts_with("host_serving ") => break line,
                Ok(_) => {}
                Err(reason) => panic!("the host printed no serving line: {reason}"),
            }
        };
        let endpoint = hex_path(&line, "endpoint_hex");
        (endpoint, line)
    }
}

impl Drop for Host {
    /// Ends the host the way a crash does and reaps it, so a later start in the same row
    /// finds the state root's lock free and no child of this row outlives it.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The path a serving line names under `key` as hex: platform bytes on Unix, four-digit UTF-16
/// units on Windows. Inputs: the line and the token name. Output: the decoded path.
fn hex_path(line: &str, key: &str) -> PathBuf {
    let prefix = format!("{key}=");
    let hex = line
        .strip_prefix("host_serving ")
        .expect("the serving line starts with its mark")
        .split(' ')
        .find_map(|token| token.strip_prefix(prefix.as_str()))
        .unwrap_or_else(|| panic!("the serving line names {key}: {line}"));
    assert!(!hex.is_empty() && hex.len().is_multiple_of(2), "{hex}");
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("the hex is well formed"))
        .collect();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(OsString::from_vec(bytes))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let units: Vec<u16> = bytes
            .chunks(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        PathBuf::from(OsString::from_wide(&units))
    }
}

/// Sends one request frame to a host and reads what it answers, in a runtime of its own.
/// A stream the host closed with no byte written reads as no answer on every platform.
/// Inputs: the endpoint path and the request body. Output: the answer bytes.
fn asked(endpoint: &Path, body: &[u8]) -> Vec<u8> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let mut stream = listener::connect(endpoint, WAIT).await.unwrap();
        let mut request = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
        request.extend_from_slice(body);
        stream.write_all(&request).await.unwrap();
        let mut answer = Vec::new();
        match tokio::time::timeout(WAIT, stream.read_to_end(&mut answer)).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) if closed(&error) && answer.is_empty() => {}
            Ok(Err(error)) => panic!("the host's answer did not read: {error}"),
            Err(_) => panic!("the host neither answered nor closed within {WAIT:?}"),
        }
        answer
    })
}

/// Whether an error is how a platform reads a stream the host closed without writing a byte.
/// Input: the error. Output: the answer.
fn closed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
    )
}

/// Every entry of a folder by name with its length, bytes and modification time, so a row
/// sees any write to it, any new entry in it and any entry gone from it.
/// Input: the folder. Output: the entries.
fn listed(folder: &Path) -> BTreeMap<OsString, Entry> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let found = entry.metadata().unwrap();
            let bytes = fs::read(entry.path()).unwrap_or_default();
            (
                entry.file_name(),
                (found.len(), bytes, found.modified().unwrap()),
            )
        })
        .collect()
}

#[test]
fn help_prints_the_usage_and_makes_no_state() {
    let (_folder, base) = fixture_base();
    let help = ran(&base, &["--help"]);
    assert!(help.status.success(), "{help:?}");
    let text = String::from_utf8(help.stdout).unwrap();
    assert!(text.starts_with(USAGE), "{text}");
    assert!(
        !state_root(&base).exists(),
        "the help form made the state root"
    );
    let unknown = ran(&base, &["--serve-everything"]);
    assert_eq!(unknown.status.code(), Some(2), "{unknown:?}");
    let problem = String::from_utf8(unknown.stderr).unwrap();
    assert!(problem.starts_with(USAGE), "{problem}");
    assert!(
        String::from_utf8(unknown.stdout).unwrap().is_empty(),
        "a usage error wrote to stdout"
    );
    assert!(
        !state_root(&base).exists(),
        "a usage error made the state root"
    );
}

#[test]
fn a_started_host_answers_a_client() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    let (endpoint, _line) = host.serving();
    assert_eq!(endpoint, state_root(&base).join(ENDPOINT_NAME));
    assert!(
        asked(&endpoint, b"hello").is_empty(),
        "the stub answered bytes"
    );
}

#[test]
fn a_second_start_on_one_state_root_is_refused() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    let (endpoint, _line) = host.serving();
    let second = ran(&base, &[]);
    assert_eq!(second.status.code(), Some(1), "{second:?}");
    let problem = String::from_utf8(second.stderr).unwrap();
    assert!(problem.contains("host_already_running"), "{problem}");
    assert!(
        asked(&endpoint, b"hello").is_empty(),
        "the first host stopped answering"
    );
}

#[test]
fn a_killed_host_starts_again_and_sweeps_its_runs() {
    let (_folder, base) = fixture_base();
    let root = state_root(&base);
    let mut first = Host::start(&base);
    let (endpoint, _line) = first.serving();
    let key = format!("{}-1", first.pid());
    let profile = root.join("sandbox-profiles").join(format!("exec-{key}.sb"));
    let run = root.join("agents").join(&key);
    fs::write(&profile, b"(version 1)").unwrap();
    fs::create_dir_all(run.join("home")).unwrap();
    fs::create_dir_all(run.join("tmp")).unwrap();
    drop(first);

    let mut second = Host::start(&base);
    let (again, _line) = second.serving();
    assert_eq!(again, endpoint);
    assert!(!profile.exists(), "the leftover profile stayed");
    assert!(!run.exists(), "the leftover run folder stayed");
    assert!(
        asked(&endpoint, b"hello").is_empty(),
        "the new host does not answer on the endpoint the dead one left"
    );
}

#[test]
fn the_host_starts_fresh_beside_a_2_4_4_store_and_never_opens_it() {
    let (_folder, base) = fixture_base();
    let root = state_root(&base);
    let vendor = root
        .parent()
        .expect("the state root sits in a vendor folder");
    let kept = [vendor.join("engine"), base.join(LEGACY_LEAF)];
    for folder in &kept {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join(ENGINE_DATABASE), b"a 2.4.4 store").unwrap();
    }
    let before: Vec<BTreeMap<OsString, Entry>> = kept.iter().map(|folder| listed(folder)).collect();

    let mut host = Host::start(&base);
    let (endpoint, _line) = host.serving();
    assert!(asked(&endpoint, b"hello").is_empty());
    drop(host);

    for (folder, before) in kept.iter().zip(before) {
        assert_eq!(listed(folder), before, "{}", folder.display());
    }
    assert!(root.is_dir(), "the 2.5 state root is missing");
}

#[cfg(target_os = "linux")]
#[test]
fn the_finding_sees_the_host_state_root() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    let (_endpoint, line) = host.serving();
    assert_eq!(hex_path(&line, "engine_root_hex"), state_root(&base));
}

#[cfg(windows)]
#[test]
fn the_windows_state_root_is_private() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    let (_endpoint, _line) = host.serving();
    let root = state_root(&base);
    let held = crazyagent_win_sandbox::private::open_dir(&root)
        .unwrap_or_else(|error| panic!("the host's state root is not private: {error}"));
    drop(held);
}
