use super::*;
use crate::linux::cgroup;
use crate::linux::cgroup::rows::terminal::{bash, on_terminal, shown};
use crate::linux::cgroup::rows::{BEATING, OWNER, WAIT, printed};
use crate::linux::helper::egress::SLIRP_PATHS;
use crate::linux::launch::own_git_rows::Site;
use crate::linux::launch::{LinuxBackend, LinuxSandbox};
use crate::net::{SandboxNetwork, SandboxRemote};
use crate::poll_support::poll_until;
use crate::profile::command::Sandbox;
use kernel_processes::exec::{End, RunId, Runs};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;

/// How long a process that still counts is given to write its next count.
const BEAT_TIME: Duration = Duration::from_millis(500);

/// A site with the launch of an agent in a worktree of its own, nested in bubblewrap.
struct Case {
    site: Site,
    launch: LinuxSandbox,
    copy: PathBuf,
}

impl Case {
    fn new() -> Self {
        let site = Site::new();
        let (launch, copy) = site.confined(&site.supervised(site.agent()));
        let backend = launch.backend();
        assert!(
            matches!(backend, LinuxBackend::Nested { .. }),
            "these rows need bubblewrap to nest an agent: {backend:?}"
        );
        Self { site, launch, copy }
    }

    fn start(&self, runs: &Runs, script: &str) -> RunId {
        let mut command = self.site.wrapped(&self.launch, &self.copy, script);
        runs.start(OWNER, &mut command, self.launch.launcher(), true)
            .unwrap()
    }
}

fn beat(folder: &Path) -> Vec<u8> {
    fs::read(folder.join("beat")).unwrap_or_default()
}

/// Whether the process of [`BEATING`] in a folder still counts. Inputs: the folder and how long it
/// is given to. Output: the answer.
fn counts(folder: &Path, within: Duration) -> bool {
    let from = beat(folder);
    poll_until(Instant::now() + within, || beat(folder) != from)
}

#[test]
fn the_stop_of_a_nested_run_is_confirmed_and_leaves_no_process_it_detached() {
    let case = Case::new();
    let runs = Runs::contained(cgroup::contained);
    let run = case.start(&runs, &format!("{BEATING}\nwhile :; do sleep 60; done"));
    assert!(counts(&case.copy, WAIT) && counts(&case.copy, WAIT));
    let asked = Instant::now();
    assert_eq!(runs.kill(OWNER, run), Ok(End::Whole));
    println!("the stop took {:?}", asked.elapsed());
    assert!(!counts(&case.copy, BEAT_TIME), "a confirmed stop left it");
}

#[test]
fn a_nested_harness_that_ends_by_itself_ends_whole_with_what_it_detached() {
    let case = Case::new();
    let runs = Runs::contained(cgroup::contained);
    let run = case.start(
        &runs,
        &format!("{BEATING}\nuntil [ -e beat ]; do sleep 0.05; done; echo gone"),
    );
    assert_eq!(printed(&runs, run), "gone\n");
    assert!(poll_until(Instant::now() + WAIT, || {
        runs.end(OWNER, run) != Ok(End::Open)
    }));
    assert_eq!(runs.end(OWNER, run), Ok(End::Whole));
    assert!(!counts(&case.copy, BEAT_TIME), "a confirmed end left it");
}

#[test]
fn the_stop_of_a_nested_run_ends_no_other_run() {
    let [kept, ended] = [Case::new(), Case::new()];
    let runs = Runs::contained(cgroup::contained);
    let script = format!("{BEATING}\nwhile :; do sleep 60; done");
    let [other, run] = [&kept, &ended].map(|case| case.start(&runs, &script));
    assert!(counts(&kept.copy, WAIT) && counts(&ended.copy, WAIT));
    assert_eq!(runs.kill(OWNER, run), Ok(End::Whole));
    assert!(!counts(&ended.copy, BEAT_TIME));
    assert!(counts(&kept.copy, WAIT), "another run ended with it");
    assert_eq!(runs.kill(OWNER, other), Ok(End::Whole));
    assert!(!counts(&kept.copy, BEAT_TIME));
}

/// A stop that comes while the run is still being set up is confirmed, and no harness starts later.
#[test]
fn a_nested_run_stopped_at_once_never_starts_its_harness() {
    let case = Case::new();
    for _ in 0..8 {
        let runs = Runs::contained(cgroup::contained);
        let run = case.start(&runs, "echo x >> started; while :; do sleep 60; done");
        assert_eq!(runs.kill(OWNER, run), Ok(End::Whole));
        let size = || fs::metadata(case.copy.join("started")).map_or(0, |file| file.len());
        let at_stop = size();
        assert!(
            !poll_until(Instant::now() + BEAT_TIME, || size() != at_stop),
            "a harness started after its stop was confirmed"
        );
    }
}

#[test]
fn a_nested_helper_that_cannot_hand_its_namespace_over_starts_no_harness() {
    let case = Case::new();
    let script = "echo started > started";
    let mut command = case.site.wrapped(&case.launch, &case.copy, script);
    let (ours, theirs) = spawn_gate::unix_pair_std().unwrap();
    ours.shutdown(Shutdown::Both).unwrap();
    command
        .env(RUN_LIFE, theirs.as_raw_fd().to_string())
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    let child = spawn_gate::spawn_handing(&mut command, OwnedFd::from(theirs)).unwrap();
    let ran = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&ran.stderr);
    assert_eq!(ran.status.code(), Some(3), "{said}");
    assert!(said.contains("was not handed over"), "{said}");
    assert_eq!(handed(&ours).unwrap().map(|_| ()), None);
    for named in ["", "2", "-1", "x", "1000000"] {
        command.env(RUN_LIFE, named);
        let ran = spawn_gate::collected(&mut command).unwrap();
        assert_eq!(ran.status.code(), Some(3), "{named:?}");
    }
    assert!(!case.copy.join("started").exists());
}

#[test]
fn a_nested_harness_finds_neither_the_socket_nor_the_handle_of_its_namespace() {
    let case = Case::new();
    let runs = Runs::contained(cgroup::contained);
    let script = r#"
env | grep CRAZYAGENT_RUN
for fd in /proc/$$/fd/*; do
    case "$(readlink "$fd")" in
        socket:*|*pidfd*) [ "${fd##*/}" -gt 2 ] && echo "$fd $(readlink "$fd")";;
    esac
done
echo done
"#;
    let run = case.start(&runs, script);
    assert_eq!(printed(&runs, run), "done\n");
    assert_eq!(runs.kill(OWNER, run), Ok(End::Whole));
}

/// The handle of a process that leads no namespace confirms nothing, and that process lives on.
#[test]
fn only_the_first_process_of_a_namespace_confirms_an_end() {
    let mut beside = Command::new("/bin/sleep");
    let mut beside = spawn_gate::spawn(beside.arg("120")).unwrap();
    let plain = Pid::from_child(&beside);
    for other in [plain, Pid::INIT] {
        let handle = pidfd_open(other, PidfdFlags::empty()).unwrap();
        assert_eq!(ended(&handle, FIRE_TIME), Err(NOT_FIRST), "{other:?}");
    }
    assert!(beside.try_wait().unwrap().is_none(), "it was ended");
    beside.kill().unwrap();
    beside.wait().unwrap();
}

#[test]
fn a_message_without_a_handle_confirms_nothing() {
    let (ours, mut theirs) = spawn_gate::unix_pair_std().unwrap();
    theirs.write_all(HANDED).unwrap();
    assert_eq!(Box::new(NestLife { ours }).end(), Err(UNREADABLE));
    let (ours, theirs) = spawn_gate::unix_pair_std().unwrap();
    assert_eq!(Box::new(NestLife { ours }).end(), Ok(()));
    drop(theirs);
}

/// Another handle of the engine's end of the hand-over socket of the run [`watched`] started last.
static WATCHED: Mutex<Option<UnixStream>> = Mutex::new(None);

/// Starts a command as [`contained`] does and keeps what [`WATCHED`] names.
fn watched(command: &mut Command) -> io::Result<(Child, Option<Box<dyn Containment>>)> {
    let (child, life) = started(command)?;
    *WATCHED.lock().unwrap() = Some(life.ours.try_clone()?);
    Ok((child, Some(Box::new(life))))
}

/// Whether no process holds the run's end of a hand-over socket any more, which the kernel tells the
/// engine's end, whatever was sent before. Inputs: the engine's end and how long to wait for it.
fn let_go(ours: &UnixStream, within: Duration) -> bool {
    let mut peer = [PollFd::new(ours, PollFlags::empty())];
    let told = fd_wait::ready(&mut peer, Some(Instant::now() + within)).unwrap();
    told == 1 && peer[0].revents().contains(PollFlags::HUP)
}

#[test]
fn a_socket_is_let_go_only_once_its_last_holder_is_gone() {
    let (ours, mut theirs) = spawn_gate::unix_pair_std().unwrap();
    theirs.write_all(HANDED).unwrap();
    let other = theirs.try_clone().unwrap();
    drop(theirs);
    assert!(!let_go(&ours, Duration::from_millis(100)));
    drop(other);
    assert!(let_go(&ours, Duration::ZERO));
}

/// The processes that carry a run's network, those of the bridge to a port of this computer and of a
/// network of its own, neither hold the socket of its stop nor keep the run from ending whole, on
/// pipes and on a terminal.
#[test]
fn a_run_with_a_bridge_and_a_network_of_its_own_ends_whole_and_neither_holds_its_socket() {
    let site = Site::new();
    let folder = site.root.join("tmp");
    let listener = spawn_gate::bind_tcp_std("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in spawn_gate::incoming_tcp_std(&listener) {
            let _ = stream.and_then(|mut stream| stream.write_all(b"hello\n"));
        }
    });
    let script = format!(
        r#"grep -o tap0 /proc/net/dev
exec 3<>/dev/tcp/127.0.0.1/{port} && read -r -t 15 said <&3 && echo "bridge $said"
cd '{}' || exit 9
{BEATING}
echo ready
while :; do sleep 60; done"#,
        folder.display()
    );
    let bridged = vec![SandboxRemote::Loopback(port)];
    let routed = vec![SandboxRemote::AnyHost(443), SandboxRemote::Loopback(port)];
    for (remotes, own) in [(bridged, false), (routed, true)] {
        let launch = site.supervised(site.agent_on(SandboxNetwork::Only(remotes)));
        let nested = matches!(launch.backend(), LinuxBackend::Nested { .. });
        assert!(nested, "no nest here: {:?}", launch.backend());
        let there = Path::new(SLIRP_PATHS[0]).is_file();
        assert_eq!(
            launch.routed().is_some(),
            own,
            "{SLIRP_PATHS:?} is there: {there}"
        );
        for terminal in [false, true] {
            let name = format!("a network of its own: {own}, on a terminal: {terminal}");
            let runs = Runs::contained(watched);
            let mut harness = bash(terminal, &script);
            let mut command = launch.wrap(harness.current_dir(&site.project)).unwrap();
            let run = if terminal {
                on_terminal(&runs, &mut command)
            } else {
                let started = runs.start(OWNER, &mut command, launch.launcher(), true);
                started.unwrap()
            };
            let screen = shown(&runs, run, "ready", &name);
            assert!(screen.contains("bridge hello"), "{name}: {screen}");
            assert_eq!(screen.contains("tap0"), own, "{name}: {screen}");
            assert!(counts(&folder, WAIT), "{name}");
            let ours = WATCHED.lock().unwrap().take().unwrap();
            assert!(let_go(&ours, WAIT), "{name}: a process holds the socket");
            let asked = Instant::now();
            assert_eq!(runs.kill(OWNER, run), Ok(End::Whole), "{name}");
            println!("{name}: the stop took {:?}", asked.elapsed());
            assert!(!counts(&folder, BEAT_TIME), "{name}: a stop left it");
            fs::remove_file(folder.join("beat")).unwrap();
        }
    }
}

/// A process that went into a user and a process namespace of its own, whose first it is and where it
/// detached another, ends with the run it came from.
#[test]
fn a_process_in_namespaces_of_its_own_is_gone_after_a_confirmed_stop() {
    let case = Case::new();
    let runs = Runs::contained(cgroup::contained);
    let script = format!(
        r#"export WITHIN=$(cat <<'END'
echo "number $$"
{BEATING}
while :; do sleep 60; done
END
)
exec perl -e '
    syscall({unshare}, {apart}) == 0 or die "no namespaces: $!\n";
    my $child = fork() // die "no process: $!\n";
    exec("/bin/bash", "-c", $ENV{{WITHIN}}) if !$child;
    waitpid($child, 0);
'"#,
        unshare = libc::SYS_unshare,
        apart = libc::CLONE_NEWUSER | libc::CLONE_NEWPID,
    );
    let run = case.start(&runs, &script);
    shown(&runs, run, "number 1\n", "the first of its own namespace");
    assert!(counts(&case.copy, WAIT) && counts(&case.copy, WAIT));
    assert_eq!(runs.kill(OWNER, run), Ok(End::Whole));
    assert!(!counts(&case.copy, BEAT_TIME), "a confirmed stop left it");
}
