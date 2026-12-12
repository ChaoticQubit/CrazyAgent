use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Once, mpsc};
use std::time::Duration;

use kernel_processes::{host_root, spawn_gate};

/// How long a row waits for the host's serving line, far above any limit a start sets.
const WAIT: Duration = Duration::from_secs(30);

/// The leaf of the 2.4.4 root the rows point `CRAZYAGENT_HOME` at, beside the fixture base.
const LEGACY_LEAF: &str = "legacy";

/// A fresh temp folder spelled as the OS names it. No input. Output: the folder, which
/// removes itself on drop, and the base inside it.
fn fixture_base() -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let full = std::fs::canonicalize(folder.path()).unwrap();
    let base = match full.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(plain) => PathBuf::from(plain),
        None => full,
    };
    (folder, base)
}

/// Every variable a host and a client read their layout from, overridden, so this machine's
/// own state root never reaches a child. Input: the base. Output: the variables.
fn fixture_env(base: &Path) -> BTreeMap<&'static str, PathBuf> {
    BTreeMap::from([
        ("HOME", base.to_path_buf()),
        ("XDG_DATA_HOME", base.to_path_buf()),
        ("LOCALAPPDATA", base.to_path_buf()),
        ("CRAZYAGENT_HOME", base.join(LEGACY_LEAF)),
    ])
}

/// Where the fixture base keeps the host's state, by the kernel rule both programs read.
/// Input: the base. Output: the state root.
fn state_root(base: &Path) -> PathBuf {
    let vars = fixture_env(base);
    host_root::host_data_root_from(|name| {
        vars.get(name).map(|path| path.as_os_str().to_os_string())
    })
    .expect("the fixture base names a state root")
}

/// The real `crazyagent-host` binary, built beside the TUI binary once per process so
/// it is never stale. No input. Output: its path.
fn host_binary() -> PathBuf {
    static BUILD: Once = Once::new();
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    BUILD.call_once(|| {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut build = Command::new(cargo);
        build
            .args(["build", "-p", "crazyagent-host", "--bin", "crazyagent-host"])
            .args(["--locked", "--offline"])
            .current_dir(manifest)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let out = spawn_gate::output(&mut build).unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    });
    let tui = Path::new(env!("CARGO_BIN_EXE_crazyagent-tui"));
    let profile = tui.parent().expect("a profile folder");
    let name = format!("crazyagent-host{}", std::env::consts::EXE_SUFFIX);
    let found = profile.join(name);
    assert!(found.is_file(), "no host binary at {}", found.display());
    found
}

/// A started host: the child and the lines of its stderr.
struct Host {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Host {
    /// Starts the real host over a fixture base. Input: the base. Output: the started host.
    fn start(base: &Path) -> Host {
        let mut command = Command::new(host_binary());
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        for (name, value) in fixture_env(base) {
            command.env(name, value);
        }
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

    /// Waits for the host's serving line within [`WAIT`]. Output: the whole line.
    fn serving(&mut self) -> String {
        loop {
            match self.lines.recv_timeout(WAIT) {
                Ok(line) if line.starts_with("host_serving ") => return line,
                Ok(_) => {}
                Err(reason) => panic!("the host printed no serving line: {reason}"),
            }
        }
    }
}

impl Drop for Host {
    /// Ends the host and reaps it, so no child of a row outlives it.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Runs the TUI binary over a fixture base with arguments and collects what it wrote.
/// Inputs: the base and the arguments. Output: the status, stdout and stderr.
fn tui(base: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_crazyagent-tui"));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, value) in fixture_env(base) {
        command.env(name, value);
    }
    spawn_gate::output(&mut command).unwrap()
}

#[test]
fn the_tui_connects_to_the_real_host_that_refuses_the_close_probe() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    let serving = host.serving();
    let endpoint = bus_gateway::listener::host_endpoint(&state_root(&base));
    assert!(
        serving.contains(&endpoint.display().to_string()),
        "{serving}"
    );
    let out = tui(&base, &[]);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let answer = br#"{"refused":"session_unknown"}"#;
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("tui_connected reply_bytes={}\n", answer.len())
    );
}

#[test]
fn the_link_is_connected_only_on_a_reply_frame() {
    use crazyagent_tui::cli::{Link, link_of};
    let body = br#"{"refused":"session_unknown"}"#.to_vec();
    assert_eq!(
        link_of(Ok(body.clone())),
        Link::Connected {
            reply_bytes: body.len()
        }
    );
    let none = io::Error::new(io::ErrorKind::UnexpectedEof, "host_unanswered");
    assert_eq!(
        link_of(Err(none)).status_line(),
        "tui_connect_failed host_unanswered"
    );
}

#[cfg(unix)]
#[test]
fn the_tui_connects_to_a_host_that_answers_the_close_probe_with_a_frame() {
    use bus_gateway::listener::{self, ClientLimits};
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().unwrap();
    std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let answer: &[u8] = br#"{"refused":"session_unknown"}"#;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let link = runtime.block_on(async {
        let limits = ClientLimits::default();
        let endpoint = listener::host_endpoint(folder.path());
        let bound = listener::bind(&endpoint, &limits).await.unwrap();
        let served = tokio::spawn(listener::serve(bound, limits, move |request| async move {
            assert_eq!(&request[4..], br#"{"op":"close","session":"probe"}"#);
            answer.to_vec()
        }));
        let link = crazyagent_tui::cli::connect(folder.path()).await;
        served.abort();
        link
    });
    assert_eq!(
        link,
        crazyagent_tui::cli::Link::Connected {
            reply_bytes: answer.len()
        }
    );
}

#[test]
fn the_tui_without_a_host_fails_and_says_so() {
    let (_folder, base) = fixture_base();
    let out = tui(&base, &[]);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let text = String::from_utf8(out.stderr).unwrap();
    assert!(text.starts_with("tui_connect_failed "), "{text}");
}

#[test]
fn the_tui_help_and_a_usage_error_are_plain() {
    let (_folder, base) = fixture_base();
    let help = tui(&base, &["--help"]);
    assert!(help.status.success());
    assert_eq!(
        String::from_utf8(help.stdout).unwrap(),
        "usage: crazyagent-tui\n"
    );
    let wrong = tui(&base, &["--nope"]);
    assert_eq!(wrong.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(wrong.stderr).unwrap(),
        "usage: crazyagent-tui\n"
    );
}

#[test]
fn the_connector_names_the_endpoint_the_host_serves() {
    assert_eq!(
        bus_gateway::listener::ENDPOINT_NAME,
        host::daemon::ENDPOINT_NAME
    );
}
