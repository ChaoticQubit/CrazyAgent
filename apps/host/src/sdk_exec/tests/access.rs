use super::*;
use crate::sdk_exec::release::release;
use crate::sdk_exec::{CLEANUP_UNCONFIRMED, Leaves, Live, RunId, held_once, run_key};
use crazyagent_win_sandbox::{container_sid, dacl, private};
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::profile::ProjectSandbox;
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::settings::{LinuxStrict, LinuxSupervisor};
use kernel_sandbox::windows::{GRANTS_FOLDER, container_for};
use std::os::windows::fs::OpenOptionsExt as _;
use std::sync::atomic::Ordering;

/// A program of Windows that ends when its input does.
const STAYS: &str = "sort.exe";
const READ_LIST: u32 = 0x0002_0000 | 0x0080;
const FOLDER_TOO: u32 = 0x0200_0000;

/// The SID of the container of a run.
fn container(live: &Live) -> Vec<u8> {
    let sandbox = live.installed.sandbox();
    let container = container_for(sandbox.project_root(), sandbox.agent_home());
    container_sid(&container).expect("a container")
}

/// Whether the container of a run is on the list of its worktree.
fn has(case: &Case, live: &Live) -> bool {
    is_listed(&case.worktree, &container(live))
}

/// Whether a container is on the list of a folder. Inputs: the folder and the container's SID.
fn is_listed(folder: &Path, sid: &[u8]) -> bool {
    !held_on(folder, sid).is_empty()
}

/// How many files of runs the grants folder holds.
fn records(case: &Case) -> usize {
    let folder = case.caps.layout.state_root().join(GRANTS_FOLDER);
    let listed = fs::read_dir(folder).expect("the grants folder");
    let names = listed.map(|item| item.expect("an item").file_name());
    names
        .filter(|name| name.to_string_lossy().starts_with("container-"))
        .count()
}

/// Installs the box of a run with the host's own hooks as the kernel does, confined to the
/// worktree and with no network, without the agent's tool folders.
fn installed(case: &Case, leaves: &Leaves) -> InstalledSandbox {
    let (home, tmp) = (&leaves.home, leaves.folder.join("tmp"));
    let none = SandboxNetwork::Only(Vec::new());
    let sandbox = ProjectSandbox::new(&HOST_HOOKS, &case.project, home, &tmp, none)
        .and_then(|sandbox| sandbox.confine_to_worktree(&case.worktree))
        .expect("the run's box");
    let (calls, strict) = (LinuxSupervisor::On, LinuxStrict::Off);
    InstalledSandbox::install(sandbox, &leaves.profile, calls, strict).expect("installed")
}

/// Makes the files of a new run of plugin [`A`], as the provider does for a start.
fn reserved(case: &Case) -> Leaves {
    let owner = case.caps.held().owner(A);
    let seq = case.caps.seq.fetch_add(1, Ordering::Relaxed);
    let leaves = case.caps.reserve(&run_key(std::process::id(), seq), owner);
    leaves.expect("reserved")
}

/// Starts a program in the box of [`installed`]. The provider has its files made and starts it, and
/// does not hold the run.
fn started(case: &Case, program: &str, args: &[&str]) -> (RunId, Live) {
    let leaves = reserved(case);
    let installed = installed(case, &leaves);
    let live = Live { leaves, installed };
    let binding = RunBinding {
        project_root: case.project.clone(),
        worktree: case.worktree.clone(),
        paths: LaunchPaths::default(),
    };
    let launch = pipe(program, args, &case.worktree);
    let words = case.caps.found(program).expect("a program of Windows");
    let id = case
        .caps
        .spawned(&binding, &launch, &case.worktree, &words, &live);
    (id.expect("the run starts"), live)
}

fn granted(case: &Case, live: &Live) {
    let granted = poll_until(Instant::now() + WAIT, || has(case, live));
    assert!(granted, "the run gets its access");
}

fn stopped(case: &Case, id: RunId, live: &Live) {
    let stopped = case.caps.runs.stop(live.leaves.owner, id);
    stopped.expect("the run is stopped");
}

#[test]
fn a_run_that_ended_has_no_access_left() {
    let case = Case::new();
    let (id, live) = started(&case, STAYS, &[]);
    granted(&case, &live);
    assert!(records(&case) > 0);
    let folders = [live.leaves.folder.clone(), live.leaves.profile.clone()];
    let container = container(&live);
    held_once(&mut case.caps.held().runs, id.0, live);

    let run = Run::from_kernel(id.0);
    case.stop(A, run).expect("stopped");
    assert!(!is_listed(&case.worktree, &container));
    assert!(folders.iter().all(|path| !path.exists()), "{folders:?}");
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));

    let (id, live) = started(&case, STAND_IN, &["where.exe"]);
    let container = self::container(&live);
    held_once(&mut case.caps.held().runs, id.0, live);
    let (_, code) = case.output(A, Run::from_kernel(id.0));
    assert!(code.is_some(), "it ended by itself");
    assert!(!is_listed(&case.worktree, &container));
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));
}

/// The flags and rights of every entry a container has on a folder.
fn held_on(folder: &Path, sid: &[u8]) -> Vec<(u8, u32)> {
    let mut asks = fs::OpenOptions::new();
    let opens = asks.access_mode(READ_LIST).custom_flags(FOLDER_TOO);
    let folder = opens.open(folder).expect("the folder opens");
    let list = private::facts(&folder).expect("read").list;
    let list = list.expect("a list");
    let entries = dacl::entries(&list).expect("whole");
    let own = entries.iter().filter(|entry| entry.sid == sid);
    own.map(|entry| (entry.flags, entry.mask)).collect()
}

/// Runs stopped one after another, each as soon as another one of the folders from the worktree up to
/// the project shows its entry, so that some stop while Windows still passes the project's entry on
/// below. None of these folders keeps an entry, whether its own or inherited.
#[test]
fn no_run_stopped_while_it_gets_its_access_keeps_any() {
    const RUNS: usize = 40;
    let case = Case::new();
    let folders: Vec<&Path> = case
        .worktree
        .ancestors()
        .take_while(|folder| folder.starts_with(&case.project))
        .collect();
    assert!(folders.len() > 2, "{folders:?}");
    for run in 0..RUNS {
        let (id, live) = started(&case, STAYS, &[]);
        let container = container(&live);
        held_once(&mut case.caps.held().runs, id.0, live);
        let shows = folders[run % folders.len()];
        let granted = poll_until(Instant::now() + WAIT, || is_listed(shows, &container));
        assert!(granted, "run {run}: {} gets no entry", shows.display());

        let stopped = case.stop(A, Run::from_kernel(id.0));
        let left: Vec<_> = folders
            .iter()
            .map(|folder| (folder, held_on(folder, &container)))
            .collect();
        assert!(
            stopped.is_ok() && left.iter().all(|(_, entries)| entries.is_empty()),
            "run {run}: stop {:?}, records {}, left {left:x?}",
            stopped.err(),
            records(&case)
        );
        assert_eq!((records(&case), case.leaves()), (0, (0, 0)), "run {run}");
    }
}

/// A run of a host that was killed: while its program is there nothing is taken from it, and
/// the next start of the host releases it.
#[test]
fn a_run_found_dead_at_the_next_start_is_released() {
    let case = Case::new();
    let (id, live) = started(&case, STAYS, &[]);
    granted(&case, &live);
    assert!(!torn_down(&live.leaves.folder, &live.leaves.profile));
    assert_eq!(sweep_leftovers(&case.caps.layout), 0);
    assert!(has(&case, &live));
    assert_eq!(case.leaves(), (1, 1));

    stopped(&case, id, &live);
    assert!(has(&case, &live), "nobody took it off");
    assert_eq!(sweep_leftovers(&case.caps.layout), 1);
    assert!(!has(&case, &live));
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));
}

/// A start that got no further than its profile, and one that was stopped while it set its
/// access, both leave nothing.
#[test]
fn a_start_that_failed_halfway_has_no_access_left() {
    let case = Case::new();
    let leaves = reserved(&case);
    installed(&case, &leaves);
    assert!(fs::metadata(&leaves.profile).expect("there").len() > 0);
    assert!(torn_down(&leaves.folder, &leaves.profile));
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));

    for _ in 0..3 {
        let (id, live) = started(&case, STAYS, &[]);
        stopped(&case, id, &live);
        assert!(torn_down(&live.leaves.folder, &live.leaves.profile));
        assert!(!has(&case, &live));
        assert_eq!((records(&case), case.leaves()), (0, (0, 0)));
    }
}

/// A release that cannot get its turn is told, and the next run of any agent does it.
#[test]
fn a_release_that_failed_is_done_before_the_next_run() {
    let case = Case::new();
    let (id, live) = started(&case, STAYS, &[]);
    granted(&case, &live);
    stopped(&case, id, &live);
    let late = private::between_changes(WAIT, || {
        let Live { leaves, .. } = &live;
        let released = release(&leaves.profile, Duration::ZERO);
        Ok(removed_after(released, &leaves.folder, &leaves.profile))
    });
    assert!(!late.expect("the turn"));
    assert!(has(&case, &live));
    assert!(records(&case) > 0);

    let released = poll_until(Instant::now() + WAIT, || {
        let next = reserved(&case);
        assert!(torn_down(&next.folder, &next.profile));
        !has(&case, &live)
    });
    assert!(released, "a later run releases it");
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));
}

/// A stop whose release cannot get its turn says so, as the run still has its access, and the next run
/// of any agent takes it.
#[test]
fn a_stop_says_when_the_access_is_not_gone() {
    let case = Case::new();
    let (id, live) = started(&case, STAYS, &[]);
    granted(&case, &live);
    let container = container(&live);
    held_once(&mut case.caps.held().runs, id.0, live);
    let stopped = private::between_changes(WAIT, || Ok(case.stop(A, Run::from_kernel(id.0))));
    let code = CLEANUP_UNCONFIRMED.to_owned();
    assert_eq!(stopped.expect("the turn"), Err(Refusal::Failed { code }));
    assert!(is_listed(&case.worktree, &container));

    let released = poll_until(Instant::now() + WAIT, || {
        let next = reserved(&case);
        assert!(torn_down(&next.folder, &next.profile));
        !is_listed(&case.worktree, &container)
    });
    assert!(released, "a later run releases it");
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));
}

/// A profile file nobody can read stops no removal, and the run is released from its record.
#[test]
fn a_run_whose_profile_is_damaged_is_released_from_its_record() {
    let case = Case::new();
    let (id, live) = started(&case, STAYS, &[]);
    granted(&case, &live);
    stopped(&case, id, &live);
    fs::write(&live.leaves.profile, "no profile").expect("damaged");
    assert!(!torn_down(&live.leaves.folder, &live.leaves.profile));
    assert_eq!(case.leaves(), (0, 0));
    assert_eq!(sweep_leftovers(&case.caps.layout), 0);
    assert!(!has(&case, &live));
    assert_eq!(records(&case), 0);
}
