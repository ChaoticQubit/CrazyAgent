use super::*;
use crate::sdk_exec::release::release;
use crate::sdk_exec::{Live, RunId};
use crazyagent_win_sandbox::{container_sid, dacl, private};
use kernel_sandbox::windows::{GRANTS_FOLDER, container_for};
use std::os::windows::fs::OpenOptionsExt as _;

/// A program of Windows that ends when its input does.
const STAYS: &str = "sort.exe";
const READ_LIST: u32 = 0x0002_0000 | 0x0080;
const FOLDER_TOO: u32 = 0x0200_0000;

/// Whether the container of a run is on the list of its worktree.
fn has(case: &Case, live: &Live) -> bool {
    let sandbox = live.installed.sandbox();
    let container = container_for(sandbox.project_root(), sandbox.agent_home());
    let sid = container_sid(&container).expect("a container");
    let mut asks = fs::OpenOptions::new();
    let folder = asks.access_mode(READ_LIST).custom_flags(FOLDER_TOO);
    let folder = folder.open(&case.worktree).expect("the worktree opens");
    let list = private::facts(&folder).expect("read").list;
    let list = list.expect("a list");
    let entries = dacl::entries(&list).expect("whole");
    entries.iter().any(|entry| entry.sid == sid)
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

/// Starts a program that stays, and takes the run out of the provider, which then never ends it.
fn started(case: &Case) -> (RunId, Live) {
    case.bind(A);
    let run = case.start(A, pipe(STAYS, &[], &case.worktree));
    run.expect("the run starts");
    let mut held = case.caps.held();
    let (id, live) = held.runs.drain().next().expect("the run is held");
    (RunId(id), live)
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
    case.bind(A);
    let run = case.start(A, pipe(STAND_IN, &["where.exe"], &case.worktree));
    case.output(A, run.expect("the run starts"));
    assert_eq!(case.leaves(), (0, 0));
    assert_eq!(records(&case), 0);
}

/// A run of a host that was killed: while its program is there nothing is taken from it, and
/// the next start of the host releases it.
#[test]
fn a_run_found_dead_at_the_next_start_is_released() {
    let case = Case::new();
    let (id, live) = started(&case);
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
    let leaves = case.caps.reserve("1-9", Owner(1)).expect("reserved");
    let binding = RunBinding {
        project_root: case.project.clone(),
        worktree: case.worktree.clone(),
        paths: LaunchPaths::default(),
    };
    case.caps.installed(&binding, &leaves).expect("installed");
    assert!(fs::metadata(&leaves.profile).expect("there").len() > 0);
    assert!(torn_down(&leaves.folder, &leaves.profile));
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));

    for _ in 0..3 {
        let (id, live) = started(&case);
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
    let (id, live) = started(&case);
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
        let next = case.caps.reserve("1-9", Owner(1)).expect("reserved");
        assert!(torn_down(&next.folder, &next.profile));
        !has(&case, &live)
    });
    assert!(released, "a later run releases it");
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));
}

/// A profile file nobody can read stops no removal, and the run is released from its record.
#[test]
fn a_run_whose_profile_is_damaged_is_released_from_its_record() {
    let case = Case::new();
    let (id, live) = started(&case);
    granted(&case, &live);
    stopped(&case, id, &live);
    fs::write(&live.leaves.profile, "no profile").expect("damaged");
    assert!(!torn_down(&live.leaves.folder, &live.leaves.profile));
    assert_eq!(case.leaves(), (0, 0));
    assert_eq!(sweep_leftovers(&case.caps.layout), 0);
    assert!(!has(&case, &live));
    assert_eq!(records(&case), 0);
}
