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
#[cfg(unix)]
use host::sdk_storage::HostLog;
use kernel_common::names::ENGINE_DATABASE;
use kernel_processes::{host_root, spawn_gate};
#[cfg(unix)]
use kernel_storage::namespace::PLUGINS;
#[cfg(unix)]
use kernel_storage::state_log::Draft;
#[cfg(unix)]
use serde_json::{Value, json};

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
        let rest = line
            .strip_prefix("host_serving ")
            .expect("the serving line starts with its mark");
        let endpoint = match rest.rsplit_once(" engine_root=") {
            Some((path, _)) => path,
            None => rest,
        };
        (PathBuf::from(endpoint), line)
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
    let found = line
        .rsplit_once(" engine_root=")
        .expect("the serving line names the engine root")
        .1;
    assert_eq!(Path::new(found), state_root(&base));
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

#[cfg(unix)]
/// The `events` body of a revision, as the host's own appends build it.
/// Input: the revision. Output: the text.
fn event_body(revision: u64) -> Result<String, kernel_storage::StorageError> {
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"r","client_id":"c"}}"#
    ))
}

#[cfg(unix)]
/// Appends one `workflow` event to a started host's store, in its own committed request, from a
/// second connection. Inputs: the state root and the body. Output: the seq.
fn logged(root: &Path, body: &[u8]) -> u64 {
    let mut db = host::store::open(root).unwrap();
    let tx = db.transaction().unwrap();
    let seq = {
        let log = HostLog::writing(&tx, Box::new(|_| Ok(())), event_body);
        log.with(|appender| {
            appender.append_plugin(
                "workflow",
                &Draft {
                    aggregate: PLUGINS,
                    kind: "WorkflowRunEnded",
                    schema: 1,
                    at_ms: 1_000,
                    body,
                },
            )
        })
        .unwrap()
    };
    tx.commit().unwrap();
    seq
}

#[cfg(unix)]
/// The hex of the owner packet for the desktop capability file the host made.
/// Input: the state root. Output: the text.
fn desktop_packet(root: &Path) -> String {
    let token = fs::read(root.join("owner-desktop.cap")).unwrap();
    let mut packet = b"CAO1".to_vec();
    packet.push(1);
    packet.extend_from_slice(&token);
    packet.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(unix)]
/// Sends one JSON request and parses the answer. Inputs: the endpoint and the request.
/// Output: the JSON, or null for no bytes.
fn call(endpoint: &Path, request: &Value) -> Value {
    let answer = asked(endpoint, &serde_json::to_vec(request).unwrap());
    if answer.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&answer).unwrap()
}

#[test]
fn a_fresh_host_makes_its_store_at_revision_zero() {
    let (_folder, base) = fixture_base();
    let root = state_root(&base);
    let mut host = Host::start(&base);
    let (_endpoint, _line) = host.serving();
    assert!(root.join(ENGINE_DATABASE).is_file());
    let read = host::store::reader(&root).unwrap();
    let revision: i64 = read
        .query_row("SELECT revision FROM state WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(revision, 0);
}

#[cfg(unix)]
#[test]
fn an_owner_client_reads_events_after_a_cursor_with_a_single_use_token() {
    let (_folder, base) = fixture_base();
    let root = state_root(&base);
    let mut host = Host::start(&base);
    let (endpoint, _line) = host.serving();
    let first = logged(&root, b"one");
    let second = logged(&root, b"two");

    let hello = call(
        &endpoint,
        &json!({"op":"hello","packet":desktop_packet(&root),"plugin":"workflow"}),
    );
    let token = hello["token"].as_str().expect("a token").to_owned();
    let opened = call(&endpoint, &json!({"op":"open","token":token}));
    let id = opened["session"].as_str().expect("a session").to_owned();
    assert_eq!(
        call(&endpoint, &json!({"op":"open","token":token}))["refused"],
        "session_token_refused"
    );

    let poll = |after: u64| {
        call(
            &endpoint,
            &json!({"op":"after","session":id,"stem":"workflow","kinds":["WorkflowRunEnded"],"after":after}),
        )
    };
    let all = poll(0);
    assert_eq!(all["events"].as_array().unwrap().len(), 2);
    let later = poll(first);
    let events = later["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["seq"], second);
    assert_eq!(events[0]["body_hex"], "74776f");
    assert_eq!(poll(second)["events"].as_array().unwrap().len(), 0);

    let refused = call(
        &endpoint,
        &json!({"op":"hello","packet":format!("{}{}", "43414f31", "01".to_owned() + &"00".repeat(32)),"plugin":"workflow"}),
    );
    assert_eq!(refused["refused"], "hello_refused");
    assert_eq!(
        call(&endpoint, &json!({"op":"close","session":id}))["closed"],
        true
    );
    assert_eq!(poll(0)["refused"], "session_unknown");
}

#[cfg(unix)]
#[test]
fn a_killed_host_leaves_old_capabilities_that_its_successor_replaces() {
    let (_folder, base) = fixture_base();
    let root = state_root(&base);
    let mut first = Host::start(&base);
    let (_endpoint, _line) = first.serving();
    let old = desktop_packet(&root);
    drop(first);

    let mut second = Host::start(&base);
    let (endpoint, _line) = second.serving();
    let new = desktop_packet(&root);
    assert_ne!(old, new);
    let refused = call(
        &endpoint,
        &json!({"op":"hello","packet":old,"plugin":"workflow"}),
    );
    assert_eq!(refused["refused"], "hello_refused");
    let admitted = call(
        &endpoint,
        &json!({"op":"hello","packet":new,"plugin":"workflow"}),
    );
    assert!(admitted["token"].is_string());
}

#[cfg(unix)]
#[test]
fn a_home_behind_a_link_still_serves_an_owner_hello() {
    let (_folder, base) = fixture_base();
    let real = base.join("real");
    fs::create_dir_all(&real).unwrap();
    let link = base.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let mut host = Host::start(&link);
    let (endpoint, _line) = host.serving();
    let root = state_root(&real);
    let hello = call(
        &endpoint,
        &json!({"op":"hello","packet":desktop_packet(&root),"plugin":"workflow"}),
    );
    assert!(hello["token"].is_string(), "{hello}");
}
