#[cfg(unix)]
#[path = "../../../crates/test_support/poll_support/mod.rs"]
mod poll_support;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
#[cfg(unix)]
use std::time::Instant;
use std::time::{Duration, SystemTime};

use bus_gateway::listener;
use host::daemon::ENDPOINT_NAME;
#[cfg(unix)]
use host::sdk_service::{OsManager, host_service};
#[cfg(unix)]
use host::service_words::Control;
use kernel_common::names::ENGINE_DATABASE;
use kernel_processes::{host_root, spawn_gate};
#[cfg(unix)]
use serde_json::{Value, json};

/// The host's usage line, which both the help form and a usage error print.
const USAGE: &str = "usage: crazyagent-host";
/// The variable in which a test names the account its host is to believe runs it.
const RUN_BY: &str = "CRAZYAGENT_TEST_RUN_BY";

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
/// one line with a bound instead of on the child; lines already read are kept, in whatever order the
/// host's threads printed them.
struct Host {
    child: Child,
    lines: mpsc::Receiver<String>,
    seen: Vec<String>,
}

impl Host {
    /// Starts the binary over a fixture base. Input: the base. Output: the started host.
    fn start(base: &Path) -> Host {
        Host::of(host_command(base, &[]))
    }

    /// Starts a command that ends as a host. Input: the command. Output: the started host.
    fn of(mut command: Command) -> Host {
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
        Host {
            child,
            lines,
            seen: Vec::new(),
        }
    }

    /// The process id the host's run names carry. Output: the id.
    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// The host's serving line, waited for within [`WAIT`]; a host that ends or stalls before
    /// it fails the row. Output: the endpoint path it printed and the whole line.
    fn serving(&mut self) -> (PathBuf, String) {
        let line = self.line("host_serving ");
        let endpoint = hex_path(&line, "endpoint_hex");
        (endpoint, line)
    }

    /// Waits within [`WAIT`] until the host has swept what an earlier one left, which on Windows it does
    /// beside serving.
    fn swept(&mut self) {
        self.line("host_swept ");
    }

    /// The first line that begins with some words, whether it was read already or is still to come; a host
    /// that ends or stalls before it fails the row. Input: the words. Output: the line.
    fn line(&mut self, words: &str) -> String {
        if let Some(line) = self.seen.iter().find(|line| line.starts_with(words)) {
            return line.clone();
        }
        loop {
            match self.lines.recv_timeout(WAIT) {
                Ok(line) => self.seen.push(line),
                Err(reason) => panic!("the host printed no line {words:?}: {reason}"),
            }
            let last = &self.seen[self.seen.len() - 1];
            if last.starts_with(words) {
                return last.clone();
            }
        }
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

/// Sends one request to a host through the client's own exchange and reads its reply frame, in
/// a runtime of its own. A host that sends no frame reads as no answer on every platform.
/// Inputs: the endpoint path and the request body. Output: the reply body, empty when the
/// exchange failed with `host_unanswered`.
fn asked(endpoint: &Path, body: &[u8]) -> Vec<u8> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        match listener::exchange(endpoint, body, WAIT).await {
            Ok(answer) => answer,
            Err(error) if error.to_string() == "host_unanswered" => Vec::new(),
            Err(error) => panic!("the host's answer did not read: {error}"),
        }
    })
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

#[cfg(unix)]
#[test]
fn a_client_that_is_slow_to_send_its_request_is_still_waited_for() {
    use std::io::Read as _;

    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    let (endpoint, _line) = host.serving();
    let short = tempfile::tempdir_in("/tmp").unwrap();
    let link = short.path().join("e");
    std::os::unix::fs::symlink(&endpoint, &link).unwrap();
    let mut client = std::os::unix::net::UnixStream::connect(&link).unwrap();
    client
        .set_read_timeout(Some(Duration::from_millis(1_500)))
        .unwrap();
    let closed = client.read(&mut [0_u8; 1]);
    let waited = closed.expect_err("the host gave up on the request");
    assert!(
        matches!(
            waited.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ),
        "{waited}"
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
    second.swept();
    assert!(!profile.exists(), "the leftover profile stayed");
    assert!(!run.exists(), "the leftover run folder stayed");
    assert!(
        asked(&endpoint, b"hello").is_empty(),
        "the new host does not answer on the endpoint the dead one left"
    );
}

#[cfg(unix)]
#[test]
fn a_started_host_deletes_a_copy_left_without_a_record_a_day_ago() {
    let (_folder, base) = fixture_base();
    let mut first = Host::start(&base);
    first.serving();
    drop(first);
    let left = state_root(&base)
        .join("plugin-folders")
        .join("a".repeat(64));
    fs::create_dir_all(&left).unwrap();
    fs::write(left.join("SKILL.md"), "left").unwrap();
    let then = SystemTime::now() - Duration::from_secs(2 * 24 * 3600);
    fs::File::open(&left).unwrap().set_modified(then).unwrap();

    let mut second = Host::start(&base);
    second.serving();
    let gone = poll_support::poll_until(Instant::now() + WAIT, || !left.exists());
    assert!(gone, "the start left the copy");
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
/// Opens a client session as one plugin over the real socket. Inputs: the endpoint, the state
/// root and the plugin. Output: the session id's hex.
fn session(endpoint: &Path, root: &Path, plugin: &str) -> String {
    let hello = call(
        endpoint,
        &json!({"op":"hello","wire":1,"packet":desktop_packet(root),"plugin":plugin}),
    );
    let token = hello["token"].as_str().expect("a token").to_owned();
    let opened = call(endpoint, &json!({"op":"open","token":token}));
    opened["session"].as_str().expect("a session").to_owned()
}

#[cfg(unix)]
#[test]
fn an_owner_client_opens_a_tier_three_session_with_a_single_use_token() {
    let (_folder, base) = fixture_base();
    let root = state_root(&base);
    let mut host = Host::start(&base);
    let (endpoint, _line) = host.serving();

    let hello = call(
        &endpoint,
        &json!({"op":"hello","wire":1,"packet":desktop_packet(&root),"plugin":"keys-help"}),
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
    assert_eq!(poll(0)["refused"], "session_kinds_refused");
    let wrong = call(
        &endpoint,
        &json!({"op":"hello","wire":1,"packet":format!("{}{}", "43414f31", "01".to_owned() + &"00".repeat(32)),"plugin":"keys-help"}),
    );
    assert_eq!(wrong["refused"], "hello_refused");
    assert_eq!(
        call(&endpoint, &json!({"op":"close","session":id}))["closed"],
        true
    );
    assert_eq!(poll(0)["refused"], "session_unknown");
}

#[cfg(unix)]
#[test]
fn a_hello_for_a_plugin_that_is_not_a_tier_three_ui_plugin_or_of_another_wire_is_refused() {
    let (_folder, base) = fixture_base();
    let root = state_root(&base);
    let mut host = Host::start(&base);
    let (endpoint, _line) = host.serving();
    let packet = desktop_packet(&root);
    for plugin in ["workflow", "agents", "comms"] {
        let refused = call(
            &endpoint,
            &json!({"op":"hello","wire":1,"packet":packet,"plugin":plugin}),
        );
        assert_eq!(refused["refused"], "session_plugin_unknown", "{plugin}");
    }
    for request in [
        json!({"op":"hello","packet":packet,"plugin":"keys-help"}),
        json!({"op":"hello","wire":2,"packet":packet,"plugin":"keys-help","newer":1}),
    ] {
        assert_eq!(call(&endpoint, &request)["refused"], "wire_version");
    }
}

#[cfg(unix)]
#[test]
fn a_call_through_the_real_host_is_the_gateways_answer_as_the_sessions_plugin() {
    let (_folder, base) = fixture_base();
    let root = state_root(&base);
    let mut host = Host::start(&base);
    let (endpoint, _line) = host.serving();
    let id = session(&endpoint, &root, "keys-help");

    let read = call(
        &endpoint,
        &json!({"op":"call","session":id,"capability":"workflow.runs","phase":"render",
            "input":r#"{"after":null,"limit":10}"#}),
    );
    assert!(read["refusal"].is_object(), "{read}");
    assert!(read["refused"].is_null(), "{read}");

    let storage = call(
        &endpoint,
        &json!({"op":"call","session":id,"capability":"storage.keys","phase":"render",
            "input":r#"{"after":null}"#}),
    );
    assert!(storage["refusal"].is_object(), "{storage}");

    let render = call(
        &endpoint,
        &json!({"op":"call","session":id,"capability":"workflow.start","phase":"render",
            "input":r#"{"project":"p","workflow":"w","input":""}"#}),
    );
    assert_eq!(render["refused"], "plugin_call_in_render");
    let act = call(
        &endpoint,
        &json!({"op":"call","session":id,"capability":"workflow.start","phase":"act",
            "input":r#"{"project":"p","workflow":"w","input":""}"#}),
    );
    assert_eq!(act["refusal"]["kind"], "not_granted", "{act}");

    let exec = call(
        &endpoint,
        &json!({"op":"call","session":id,"capability":"exec.start","phase":"act",
            "input":r#"{"launch":{"kind":"pipe","program":"git","args":[],"folder":"/","env":[],"terminal":false,"rows":24,"cols":80}}"#}),
    );
    assert_eq!(exec["refusal"]["kind"], "not_granted", "{exec}");

    let put = call(
        &endpoint,
        &json!({"op":"call","session":id,"capability":"storage.put","phase":"act",
            "input":r#"{"key":"k","value":""}"#}),
    );
    assert_eq!(put["refusal"]["kind"], "not_granted", "{put}");
    let store = rusqlite::Connection::open(root.join(ENGINE_DATABASE)).unwrap();
    let logged: i64 = store
        .query_row(
            "SELECT COUNT(*) FROM state_log WHERE kind = 'CallRefused'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(logged >= 1, "the refusals of this run are logged");

    call(&endpoint, &json!({"op":"close","session":id}));
    let closed = call(
        &endpoint,
        &json!({"op":"call","session":id,"capability":"workflow.runs","phase":"render",
            "input":r#"{"after":null,"limit":10}"#}),
    );
    assert_eq!(closed["refused"], "session_unknown");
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
        &json!({"op":"hello","wire":1,"packet":old,"plugin":"keys-help"}),
    );
    assert_eq!(refused["refused"], "hello_refused");
    let admitted = call(
        &endpoint,
        &json!({"op":"hello","wire":1,"packet":new,"plugin":"keys-help"}),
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
        &json!({"op":"hello","wire":1,"packet":desktop_packet(&root),"plugin":"keys-help"}),
    );
    assert!(hello["token"].is_string(), "{hello}");
}

#[test]
fn the_service_form_ends_without_a_restart_for_another_root_or_a_running_host() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    let _serving = host.serving();
    let root = state_root(&base).into_os_string().into_string().unwrap();
    let second = ran(&base, &["engine", "--home", &root]);
    assert_eq!(second.status.code(), Some(0), "{second:?}");
    let elsewhere = ran(&base, &["engine", "--home", "/elsewhere"]);
    assert_eq!(elsewhere.status.code(), Some(0), "{elsewhere:?}");
    let problem = String::from_utf8(elsewhere.stderr).unwrap();
    assert!(problem.contains("host_service_root_mismatch"), "{problem}");
}

/// Runs one installer capability against the host's store as the installer plugin, in one
/// committed write. Inputs: the state root, the capability and the call. Output: its answer.
#[cfg(unix)]
fn as_installers<T>(
    root: &Path,
    capability: &'static sdk::Capability,
    call: impl FnOnce(&dyn sdk::Host) -> Result<T, sdk::Refusal>,
) -> T {
    let mut db = rusqlite::Connection::open(root.join(ENGINE_DATABASE)).unwrap();
    db.busy_timeout(WAIT).unwrap();
    let switches = host::switches::HostSwitches::load(&db);
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let serving = std::sync::Arc::new(host::serving::Serving::new());
    let answer = {
        let log = host::serving::writing(&tx, &serving);
        let storage = host::sdk_storage::StorageCaps::new(&log, 1);
        let providers = sdk_host::Providers {
            storage: &storage,
            ..sdk_host::Providers::NONE
        };
        let emits = host::sdk_emit::HostEmits::bundled(&log, 1);
        bus_gateway::Gateway::new(
            host::gateway::bundled_grants(),
            host::gateway::host_refusals(),
            &switches,
        )
        .with_emits(&emits)
        .bind_for("installers", capability, |caller| {
            call(&sdk_host::Bound::new(caller, &providers))
        })
        .unwrap()
    };
    tx.commit().unwrap();
    answer
}

/// Queues one install in the store of a host that ran and stopped, with `script` as the npm
/// of the setup folder, for the next host's tick to run. Input: the home and the script.
#[cfg(unix)]
fn queue_install(base: &Path, script: &str) {
    use crazyagent_plugin_installers::INSTALLER;
    use sdk::generated::installer::{self, Serve as _};
    use std::os::unix::fs::PermissionsExt;

    let root = state_root(base);
    let mut first = Host::start(base);
    first.serving();
    drop(first);

    let bin = root.join("setup/node/bin");
    fs::create_dir_all(&bin).unwrap();
    for folder in [root.join("setup"), root.join("setup/node"), bin.clone()] {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(bin.join("npm"), script).unwrap();
    fs::set_permissions(bin.join("npm"), fs::Permissions::from_mode(0o755)).unwrap();
    as_installers(&root, &installer::INSTALL_MANY, |host| {
        INSTALLER.install_many(host, "host", vec!["codex".to_owned()])
    });
}

/// A host running an install that will not end on its own for a minute. Output: its home's
/// folder, the home, the host and the process group of the install.
#[cfg(unix)]
fn installing_host() -> (tempfile::TempDir, PathBuf, Host, rustix::process::Pid) {
    let (folder, base) = fixture_base();
    let started = base.join("npm-pid");
    let script = format!(
        "#!/bin/sh\necho $$ > '{0}.part' && mv '{0}.part' '{0}'\n/bin/sleep 60\n",
        started.display()
    );
    queue_install(&base, &script);
    let mut host = Host::start(&base);
    host.serving();
    let found = poll_support::poll_until(std::time::Instant::now() + WAIT, || started.exists());
    assert!(found, "the install never started");
    let pid = fs::read_to_string(&started)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let group = rustix::process::Pid::from_raw(pid).unwrap();
    (folder, base, host, group)
}

#[cfg(unix)]
fn terminate(host: &Host) {
    let pid = i32::try_from(host.pid()).unwrap();
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
}

/// Asserts that the host ends within `bound` on the exit `code`, and that nothing of the
/// install's group outlives it.
#[cfg(unix)]
fn left_within(
    host: &mut Host,
    group: rustix::process::Pid,
    bound: std::time::Duration,
    code: i32,
) {
    let mut status = None;
    let ended = poll_support::poll_until(std::time::Instant::now() + bound, || {
        status = host.child.try_wait().unwrap();
        status.is_some()
    });
    assert!(ended, "the host was still running after {bound:?}");
    assert_eq!(status.unwrap().code(), Some(code));
    let gone = poll_support::poll_until(std::time::Instant::now() + WAIT, || {
        rustix::process::test_kill_process_group(group) == Err(rustix::io::Errno::SRCH)
    });
    assert!(gone, "the install outlived the host");
}

#[cfg(unix)]
#[test]
fn a_terminated_host_ends_a_running_install_within_thirty_seconds() {
    use crazyagent_plugin_installers::INSTALLER;
    use sdk::generated::installer::{self, Serve as _};

    let (_folder, base, mut host, group) = installing_host();
    terminate(&host);

    left_within(&mut host, group, std::time::Duration::from_secs(29), 1);

    let last = as_installers(&state_root(&base), &installer::LAST, |host| {
        INSTALLER.last(host, "host", "codex".to_owned())
    });
    assert!(last.is_none(), "a cut install is run again, not recorded");
}

#[cfg(unix)]
#[test]
fn a_second_sigterm_leaves_at_once() {
    let (_folder, _base, mut host, group) = installing_host();
    terminate(&host);
    let heard = std::iter::from_fn(|| host.lines.recv_timeout(WAIT).ok())
        .find(|line| line.contains("host_stopping"));
    assert!(heard.is_some(), "the host did not say it is stopping");
    terminate(&host);

    left_within(&mut host, group, std::time::Duration::from_secs(5), 1);
}

/// The owner agreed to end the install, so the host may not wait for it.
#[cfg(unix)]
#[test]
fn a_host_the_owner_stops_ends_a_running_install_within_thirty_seconds() {
    let (_folder, base, mut host, group) = installing_host();
    let root = state_root(&base);
    let stop = json!({"op":"stop","packet":desktop_packet(&root),"agents":true});
    let endpoint = root.join(ENDPOINT_NAME);

    assert_eq!(call(&endpoint, &stop), json!({"stopping": true}));

    left_within(&mut host, group, std::time::Duration::from_secs(29), 0);
}

/// An install queued while no host runs is taken by the next host's tick and run through
/// the npm of the setup folder.
#[cfg(unix)]
#[test]
fn a_queued_install_is_run_by_the_hosts_tick() {
    use crazyagent_plugin_installers::INSTALLER;
    use sdk::generated::installer::{self, Serve as _};

    let (_folder, base) = fixture_base();
    let root = state_root(&base);
    queue_install(&base, "#!/bin/sh\necho fake npm \"$@\"\n");

    let mut second = Host::start(&base);
    second.serving();
    let mut ended = None;
    let ran = poll_support::poll_until(std::time::Instant::now() + WAIT, || {
        ended = as_installers(&root, &installer::LAST, |host| {
            INSTALLER.last(host, "host", "codex".to_owned())
        });
        ended.is_some()
    });
    assert!(ran, "the queue never ran");
    let ended = ended.unwrap();
    let output = String::from_utf8_lossy(&ended.output).into_owned();
    assert!(ended.ok, "{:?} {output}", ended.code);
    assert!(output.contains("fake npm install"), "{output}");
    assert!(output.contains("--ignore-scripts"), "{output}");
}

#[cfg(unix)]
#[test]
fn a_terminated_host_stops_as_it_does_when_asked() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    let (endpoint, _) = host.serving();
    let pid = i32::try_from(host.pid()).unwrap();
    let pid = rustix::process::Pid::from_raw(pid).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
    let said = std::iter::from_fn(|| host.lines.recv_timeout(WAIT).ok())
        .find(|line| line.contains("host_terminated"));
    assert!(said.is_some(), "the host did not say why it stopped");
    let status = host.child.wait().unwrap();
    assert_eq!(status.code(), Some(1), "a supervisor starts it again");
    assert!(!endpoint.exists() || std::os::unix::net::UnixStream::connect(&endpoint).is_err());
}

/// A store an earlier build left, with one account, one project and no pool, has its pool once
/// the host serves; a pool deleted since then is not made by the next start.
#[test]
fn a_start_makes_the_pool_of_the_one_account_an_earlier_build_left() {
    let (_folder, base) = fixture_base();
    let store = rusqlite::Connection::open(put_old_store(&base)).unwrap();
    store.busy_timeout(WAIT).unwrap();
    store
        .execute_batch(
            "DROP TABLE model_first_pool; DROP TABLE model_signed_out;
             INSERT INTO model_accounts(provider,method,name,url,model,keyed,signed_in)
             VALUES('local','url','Here','http://127.0.0.1:9/v1','m',0,1);
             INSERT INTO plugin_records(plugin,key,value,put_seq)
             VALUES('projects','p/alpha',x'7b7d',1);",
        )
        .unwrap();
    let held = || {
        let sql = "SELECT group_concat(p.name || ':' || m.account || ':' || j.project)
             FROM model_pools p JOIN model_pool_members m ON m.pool=p.id
             JOIN model_pool_projects j ON j.pool=p.id";
        store
            .query_row(sql, [], |row| row.get::<_, Option<String>>(0))
            .unwrap()
    };
    let mut second = Host::start(&base);
    second.serving();
    assert_eq!(held().as_deref(), Some("Main pool:1:alpha"));
    drop(second);
    store
        .execute_batch(
            "DELETE FROM model_pools; DELETE FROM model_pool_members;
             DELETE FROM model_pool_projects;",
        )
        .unwrap();
    let mut third = Host::start(&base);
    third.serving();
    assert_eq!(held(), None);
}

#[cfg(unix)]
#[test]
fn an_engine_the_app_started_is_found_and_ended_without_the_service_manager() {
    let (_temp, base) = fixture_base();
    let root = state_root(&base);
    let mut app = Host::start(&base);
    app.serving();
    let service =
        host_service(PathBuf::from(env!("CARGO_BIN_EXE_crazyagent-host")), &root).unwrap();
    let engine = OsManager.engine(&service).unwrap();
    assert_eq!(engine.pid, Some(app.pid()));
    assert_eq!(engine.work, Some(0));
    OsManager.end(&service, &engine).unwrap();
    assert_eq!(OsManager.engine(&service), None);
}

/// The statements a build of 2026-12-29 made its store with, before a spent reset named its
/// pool.
const OLD_STORE: &str = include_str!("../src/store/tests/old/a773b2ab9e.sql");

/// Makes a folder and those above it that only this user can open.
fn private_folder(folder: &Path) {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder).unwrap();
}

/// Puts a store an earlier build made, with one open reset, in the state root of a base that
/// had no host yet. Output: the store's path.
fn put_old_store(base: &Path) -> PathBuf {
    let root = state_root(base);
    private_folder(&root);
    let path = root.join(ENGINE_DATABASE);
    let store = rusqlite::Connection::open(&path).unwrap();
    store
        .query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))
        .unwrap();
    store.execute_batch(OLD_STORE).unwrap();
    store
        .execute_batch(
            "INSERT INTO model_reset_spends(account,key,origin,state,requested_ms)
             VALUES(1,'key-1','one_click','unknown',7);",
        )
        .unwrap();
    path
}

/// The key and state of the one reset in a store of today.
fn reset(store: &Path) -> (String, String) {
    let db = rusqlite::Connection::open(store).unwrap();
    let sql = "SELECT key, state FROM model_reset_spends WHERE pool IS NULL";
    db.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
}

/// How many files lie in the folder of the store's copies.
fn copies(store: &Path) -> usize {
    fs::read_dir(store.with_file_name("backups"))
        .unwrap()
        .count()
}

#[test]
fn a_host_serves_on_the_store_an_earlier_build_left() {
    let (_folder, base) = fixture_base();
    let store = put_old_store(&base);
    let mut host = Host::start(&base);
    host.serving();
    drop(host);
    assert_eq!(reset(&store), ("key-1".to_owned(), "unknown".to_owned()));
    assert_eq!(copies(&store), 1);
}

#[test]
fn of_two_hosts_that_start_at_once_one_changes_an_old_store() {
    let (_folder, base) = fixture_base();
    let store = put_old_store(&base);
    let mut hosts = [Host::start(&base), Host::start(&base)];
    let mut served = 0;
    for host in &mut hosts {
        while let Ok(line) = host.lines.recv_timeout(WAIT) {
            assert!(!line.contains("host_store"), "{line}");
            if line.starts_with("host_serving ") {
                served += 1;
                break;
            }
            if line == "host_already_running" {
                break;
            }
        }
    }
    assert_eq!(served, 1);
    drop(hosts);
    assert_eq!(reset(&store).0, "key-1");
    assert_eq!(copies(&store), 1);
}

/// The store and its write-ahead log as they lie on the disk.
fn store_files(store: &Path) -> [Option<Vec<u8>>; 2] {
    ["engine.db", "engine.db-wal"].map(|name| fs::read(store.with_file_name(name)).ok())
}

/// Checks that a host does not start and tells its owner why. Inputs: the host, the code and
/// what the words start with.
#[track_caller]
fn ends_told(mut host: Host, code: &str, words: &str) {
    let mut said = Vec::new();
    while let Ok(line) = host.lines.recv_timeout(WAIT) {
        assert!(
            !line.starts_with("host_serving "),
            "the host serves: {said:?}"
        );
        said.push(line);
    }
    assert_eq!(said.last().map(String::as_str), Some(code), "{said:?}");
    let line = said.iter().find_map(|line| line.strip_prefix("host_says "));
    assert!(line.is_some_and(|line| line.starts_with(words)), "{said:?}");
    assert_eq!(host.child.wait().unwrap().code(), Some(1));
}

/// A host an administrator runs, or one whose account Windows does not tell, ends before it
/// makes anything, in the words the shell shows its owner.
#[test]
fn a_host_run_as_administrator_makes_nothing_and_says_why() {
    for (by, code, words) in [
        (
            "administrator",
            "host_run_as_administrator",
            "CrazyAgent runs as administrator, so it didn't start.",
        ),
        (
            "always_administrator",
            "host_always_administrator",
            "This Windows account always runs programs as administrator, so CrazyAgent didn't start.",
        ),
        (
            "unknown",
            "host_account_unread",
            "CrazyAgent can't tell whether it runs as administrator, so it didn't start.",
        ),
    ] {
        let (_folder, base) = fixture_base();
        let before = listed(&base);
        let mut command = host_command(&base, &[]);
        command.env(RUN_BY, by);
        ends_told(Host::of(command), code, words);
        assert_eq!(listed(&base), before);
    }
}

/// The login service's host ends well when an administrator runs it, so the service manager
/// does not start it again and again.
#[test]
fn a_service_host_run_as_administrator_is_not_started_again() {
    let (_folder, base) = fixture_base();
    let root = state_root(&base);
    let mut command = host_command(&base, &["engine", "--home", root.to_str().unwrap()]);
    command
        .env(RUN_BY, "administrator")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let done = spawn_gate::output(&mut command).unwrap();
    assert_eq!(done.status.code(), Some(0));
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(said.ends_with("host_run_as_administrator\n"), "{said}");
    assert!(!root.exists());
}

#[test]
fn a_host_leaves_a_newer_store_as_it_is_and_says_why() {
    let (_folder, base) = fixture_base();
    let store = put_old_store(&base);
    let newer = rusqlite::Connection::open(&store).unwrap();
    newer.pragma_update(None, "user_version", 9_999).unwrap();
    drop(newer);
    let before = store_files(&store);
    ends_told(
        Host::start(&base),
        "host_store_newer",
        "A newer version of CrazyAgent has used your data",
    );
    assert_eq!(store_files(&store), before);
    assert!(!store.with_file_name("backups").exists());
}

/// A host whose files may each hold no more than 1 MiB, whose writes past that fail as they
/// do on a full disk, cannot copy a larger store.
#[cfg(unix)]
#[test]
fn a_host_that_has_no_room_for_a_copy_leaves_the_old_store_and_says_so() {
    let (_folder, base) = fixture_base();
    let store = put_old_store(&base);
    let filled = rusqlite::Connection::open(&store).unwrap();
    filled
        .execute_batch("INSERT INTO events VALUES (1, hex(zeroblob(1500000)));")
        .unwrap();
    drop(filled);
    let before = store_files(&store);
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "trap '' XFSZ; ulimit -f 2048; exec \"$0\""])
        .arg(env!("CARGO_BIN_EXE_crazyagent-host"))
        .envs(fixture_env(&base))
        .stdin(Stdio::null());
    ends_told(
        Host::of(command),
        "host_store_copy",
        "CrazyAgent has to update your data and could not make a safety copy",
    );
    assert_eq!(store_files(&store), before);
    assert_eq!(copies(&store), 0, "a part of a copy stayed");
    let mut host = Host::start(&base);
    host.serving();
    drop(host);
    assert_eq!(reset(&store).0, "key-1");
}
