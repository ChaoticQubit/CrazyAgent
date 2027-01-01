use super::*;
use crate::host_binary::build_host;
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::OnceLock;

/// Cargo's target folder, the one above this test binary that holds `CACHEDIR.TAG`.
fn target_root() -> PathBuf {
    std::env::current_exe()
        .unwrap()
        .ancestors()
        .find(|folder| folder.join("CACHEDIR.TAG").is_file())
        .expect("the test binary lies under cargo's target folder")
        .to_path_buf()
}

/// The real host binary, built once per process.
pub(crate) fn host_binary() -> &'static Path {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT.get_or_init(|| build_host(&target_root()))
}

/// Ends a background host once this test process is gone, however it went: a shell waits on
/// a pipe this process holds, and then ends that pid if it still names a host under test. The
/// shell is in a group of its own, so what ends the test's group leaves it to do that.
#[cfg(unix)]
pub(crate) fn ends_with_the_test(sidecar: &Sidecar) {
    use std::os::unix::process::CommandExt as _;
    static WATCHERS: std::sync::Mutex<Vec<std::process::Child>> = std::sync::Mutex::new(Vec::new());
    let Some(child) = sidecar.child.as_ref() else {
        return;
    };
    let watcher = Command::new("/bin/sh")
        .args([
            "-c",
            "read -r _; /bin/ps -o command= -p \"$1\" | /usr/bin/grep -q host-under-test && kill \"$1\"",
            "watcher",
            &child.id().to_string(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    WATCHERS.lock().unwrap().push(watcher);
}

pub(crate) fn fixture_env(base: &Path) -> BTreeMap<&'static str, PathBuf> {
    BTreeMap::from([
        ("HOME", base.to_path_buf()),
        ("XDG_DATA_HOME", base.to_path_buf()),
        ("LOCALAPPDATA", base.to_path_buf()),
        ("CRAZYAGENT_HOME", base.join("legacy")),
    ])
}

/// A real host that also ends when its starter's end of its input closes.
fn host_over(base: &Path) -> Command {
    let mut command = Sidecar::owned(host_binary());
    command.envs(fixture_env(base));
    command
}

#[cfg(unix)]
#[test]
fn a_later_build_of_the_helper_leaves_the_file_a_row_starts_in_place() {
    use std::os::unix::fs::MetadataExt;
    let given = host_binary();
    let before = std::fs::metadata(given).unwrap().ino();
    build_host(&target_root());
    let after = std::fs::metadata(given).map(|meta| meta.ino()).ok();
    assert_eq!(after, Some(before), "{}", given.display());
}

const STAND_IN_ENV: &str = "CRAZYAGENT_SHELL_STAND_IN";

fn stand_in(mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "sidecar::tests::stand_in_host", "--nocapture"])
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

/// Waits for the end of the input the starter holds, and then ends this stand-in.
fn until_let_go() -> ! {
    let _ = io::copy(&mut io::stdin(), &mut io::sink());
    std::process::exit(0);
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
        "says" => {
            writeln!(err, "{}", serving_line()).unwrap();
            writeln!(err, "a line of the log").unwrap();
            writeln!(err, "host_says The first words.").unwrap();
            writeln!(err, "said host_says elsewhere").unwrap();
            writeln!(err, "host_says The second words.").unwrap();
            std::process::exit(0);
        }
        "relative" => {
            writeln!(err, "{}", record_of(Path::new("relative.sock"))).unwrap();
            until_let_go();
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
            until_let_go();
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

/// What a serving host says to its owner is kept for the client, and no other line is.
#[test]
fn a_serving_hosts_words_for_its_owner_are_kept_once() {
    let sidecar = Sidecar::launch(stand_in("says")).unwrap();
    let mut heard = Vec::new();
    while let Ok(words) = sidecar.words.recv_timeout(Duration::from_secs(60)) {
        heard.push(words);
    }
    assert_eq!(heard, ["The first words.", "The second words."]);
    assert!(sidecar.words().is_empty());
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
        command.args(["-c", "exec 2>&-; exec cat"]);
        let _ = done.send(Sidecar::launch(command).map(|_| ()));
    });
    let result = outcome
        .recv_timeout(Duration::from_secs(20))
        .expect("the start returns once stderr closes");
    assert!(matches!(result, Err(LinkError::Refused(_))));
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
    ends_with_the_test(&first);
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
    let (input, _held) = io::pipe().unwrap();
    let mut command = Command::new("cat");
    command.stdin(input).stdout(Stdio::piped());
    let mut child = command.spawn().unwrap();
    drop(command);
    let mut out = child.stdout.take().unwrap();
    drop(Pending(Some(child)));
    let mut rest = Vec::new();
    out.read_to_end(&mut rest).unwrap();
}

#[test]
fn a_failure_reason_is_cut_to_the_bound_on_a_character_edge() {
    let long = "é".repeat(FAILURE_BYTES_MAX);
    let cut = clipped(&long);
    assert!(cut.len() <= FAILURE_BYTES_MAX);
    assert!(long.starts_with(&cut));
    assert_eq!(clipped("short"), "short");
}

#[test]
fn a_client_started_host_runs_in_its_own_folder() {
    let program = std::env::temp_dir().join("app").join("crazyagent-host");
    let (command, _) = Sidecar::apart(&program);
    assert_eq!(command.get_current_dir(), program.parent());
}

#[cfg(unix)]
#[test]
fn a_background_host_is_told_so_and_leads_a_group_of_its_own() {
    let shell = Sidecar::background(Path::new("/bin/sh"));
    assert_eq!(shell.get_args().collect::<Vec<_>>(), [super::BACKGROUND]);
    let mut child = grouped_stand_in();
    let group = std::process::Command::new("/bin/ps")
        .args(["-o", "pgid=", "-p", &child.id().to_string()])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&group.stdout).trim(),
        child.id().to_string()
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A program started as a background host is. It stops writing once its unread output is
/// full, and ends when nothing holds the other end, however the test ends.
#[cfg(unix)]
fn grouped_stand_in() -> std::process::Child {
    Sidecar::background(Path::new("/usr/bin/yes"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn the_group_rows_program_ends_once_the_test_lets_go_of_its_pipes() {
    let mut child = grouped_stand_in();
    let pid = child.id().to_string();
    drop((child.stdin.take(), child.stdout.take()));
    let (ended, told) = mpsc::channel();
    std::thread::spawn(move || ended.send(child.wait().map(|_| ())));
    let by_itself = told.recv_timeout(Duration::from_secs(10)).is_ok();
    if !by_itself {
        Command::new("kill").arg(&pid).status().unwrap();
    }
    assert!(by_itself, "a test cut short would leave pid {pid} running");
}

#[test]
fn a_host_that_cannot_use_its_store_tells_its_owner_in_plain_words() {
    let base = tempfile::tempdir().unwrap();
    let sidecar = Sidecar::launch(host_over(base.path())).unwrap();
    let store = sidecar.endpoint().with_file_name("engine.db");
    drop(sidecar);
    for file in ["engine.db-wal", "engine.db-shm"] {
        let _ = std::fs::remove_file(store.with_file_name(file));
    }
    std::fs::write(&store, [0x5a; 8192]).unwrap();
    let Err(refusal) = Sidecar::launch(host_over(base.path())) else {
        panic!("a host with a damaged store must not serve");
    };
    let told = refusal.to_string();
    assert!(told.starts_with("The data file engine.db in "), "{told}");
    assert!(told.ends_with("in the folder backups there."), "{told}");
    assert!(!told.contains("host_"), "a code is left in it: {told}");
}
