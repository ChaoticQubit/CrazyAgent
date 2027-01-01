use super::*;
use crate::linux::cgroup;
use crate::linux::cgroup::rows::{BEATING, OWNER, WAIT, printed};
use crate::linux::launch::own_git_rows::Site;
use crate::linux::launch::{LinuxBackend, LinuxSandbox};
use crate::poll_support::poll_until;
use kernel_processes::exec::{End, RunId, Runs};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;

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
    use std::io::Write;
    let (ours, mut theirs) = spawn_gate::unix_pair_std().unwrap();
    theirs.write_all(HANDED).unwrap();
    assert_eq!(Box::new(NestLife { ours }).end(), Err(UNREADABLE));
    let (ours, theirs) = spawn_gate::unix_pair_std().unwrap();
    assert_eq!(Box::new(NestLife { ours }).end(), Ok(()));
    drop(theirs);
}
