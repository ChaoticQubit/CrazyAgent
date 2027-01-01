use super::*;
use crate::sdk_exec::release::release;
use crate::sdk_exec::{Leaves, Live, RunId, held_once, run_key};
use crazyagent_win_sandbox::{container_sid, dacl, private, request};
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
fn installed(binding: &RunBinding, leaves: &Leaves) -> InstalledSandbox {
    let (home, tmp) = (&leaves.home, leaves.folder.join("tmp"));
    let none = SandboxNetwork::Only(Vec::new());
    let sandbox = ProjectSandbox::new(&HOST_HOOKS, &binding.project_root, home, &tmp, none)
        .and_then(|sandbox| sandbox.confine_to_worktree(&binding.worktree))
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
    started_in(case, &bound(case), program, args)
}

/// The case's own project and worktree.
fn bound(case: &Case) -> RunBinding {
    RunBinding {
        project_root: case.project.clone(),
        worktree: case.worktree.clone(),
        paths: LaunchPaths::default(),
    }
}

fn started_in(case: &Case, binding: &RunBinding, program: &str, args: &[&str]) -> (RunId, Live) {
    let leaves = reserved(case);
    let installed = installed(binding, &leaves);
    let live = Live { leaves, installed };
    let launch = pipe(program, args, &binding.worktree);
    let words = case.caps.found(program).expect("a program of Windows");
    let id = case
        .caps
        .spawned(binding, &launch, &binding.worktree, &words, &live);
    (id.expect("the run starts"), live)
}

/// Waits until nothing goes on for the runs that ended.
fn settled(case: &Case) {
    assert!(case.caps.later.idle(WAIT), "the runs that ended are done");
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
    settled(&case);
    assert!(!is_listed(&case.worktree, &container));
    assert!(folders.iter().all(|path| !path.exists()), "{folders:?}");
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));

    let (id, live) = started(&case, STAND_IN, &["where.exe"]);
    let container = self::container(&live);
    held_once(&mut case.caps.held().runs, id.0, live);
    let (_, code) = case.output(A, Run::from_kernel(id.0));
    assert!(code.is_some(), "it ended by itself");
    settled(&case);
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
        settled(&case);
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
    installed(&bound(&case), &leaves);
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

/// A release that cannot get its turn is not done again before a later run, which nobody has to wait
/// for it, but at the next start of the host.
#[test]
fn a_release_that_failed_is_done_at_the_next_start_of_the_host() {
    let case = Case::new();
    let (id, live) = started(&case, STAYS, &[]);
    granted(&case, &live);
    stopped(&case, id, &live);
    let late = private::between_changes(WAIT, || {
        let Live { leaves, .. } = &live;
        let released = release(&leaves.profile, Duration::ZERO);
        assert_eq!(released, Release::Failed(None));
        Ok(removed_after(released, &leaves.folder, &leaves.profile))
    });
    assert!(!late.expect("the turn"));
    assert!(has(&case, &live));
    let kept = records(&case);
    assert!(kept > 0);

    let next = reserved(&case);
    assert!(torn_down(&next.folder, &next.profile));
    assert!(has(&case, &live), "a later run does not do it");
    assert_eq!(records(&case), kept);

    assert_eq!(sweep_leftovers(&case.caps.layout), 0);
    assert!(!has(&case, &live));
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));
}

/// A stop, and a read of a run that ended by itself, answer once its processes have ended, also while
/// nobody can take its access back; that is done as soon as somebody can, with nobody asking again.
#[test]
fn a_run_is_ended_before_its_access_is_gone() {
    const AT_ONCE: Duration = Duration::from_secs(2);
    let case = Case::new();
    let (id, live) = started(&case, STAYS, &[]);
    granted(&case, &live);
    let stays = container(&live);
    held_once(&mut case.caps.held().runs, id.0, live);
    let (other, live) = started(&case, STAND_IN, &["where.exe"]);
    granted(&case, &live);
    let ends = container(&live);
    let ended = poll_until(Instant::now() + WAIT, || {
        let owner = live.leaves.owner;
        case.caps.runs.read(owner, other, 0).expect("reads").ended
    });
    assert!(ended, "the second one ends by itself");
    held_once(&mut case.caps.held().runs, other.0, live);

    let held = private::between_changes(WAIT, || {
        let began = Instant::now();
        assert_eq!(case.stop(A, Run::from_kernel(id.0)), Ok(()));
        let read = case.read(A, Run::from_kernel(other.0), 0);
        assert!(read.expect("read").ended);
        assert_eq!(case.stop(A, Run::from_kernel(other.0)), Ok(()));
        assert!(began.elapsed() < AT_ONCE, "{:?}", began.elapsed());
        assert!(!case.caps.later.idle(Duration::ZERO), "it goes on");
        Ok([&stays, &ends].map(|sid| is_listed(&case.worktree, sid)))
    });
    assert_eq!(held.expect("the turn"), [true, true]);
    settled(&case);
    assert!(
        ![&stays, &ends]
            .map(|sid| is_listed(&case.worktree, sid))
            .contains(&true)
    );
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));
}

/// A worktree with a very large folder. Its run's stop answers at once, another agent starts, runs
/// and ends in a project of its own while the large folder is still gone through, and the worktree can
/// be removed meanwhile.
#[test]
fn a_very_large_worktree_holds_up_neither_its_stop_nor_another_agent() {
    const FILES: usize = 40_000;
    const AT_ONCE: Duration = Duration::from_secs(2);
    let case = Case::new();
    let other = case.project.with_file_name("other");
    let other = RunBinding {
        worktree: linked_worktree(&other),
        project_root: other,
        paths: LaunchPaths::default(),
    };
    let large = case.worktree.join("large");
    fs::create_dir(&large).expect("a folder");
    let began = Instant::now();
    for file in 0..FILES {
        fs::write(large.join(format!("{file}.txt")), b"").expect("a file");
    }
    let made = began.elapsed();
    let record = |sid: &[u8], live: &Live| {
        assert_eq!(container(live), sid);
        let sandbox = live.installed.sandbox();
        let name = container_for(sandbox.project_root(), sandbox.agent_home());
        let grants = case.caps.layout.state_root().join(GRANTS_FOLDER);
        grants.join(format!("container-{name}.grants"))
    };
    let began = Instant::now();
    let (id, live) = started(&case, STAND_IN, &["where.exe"]);
    let first = container(&live);
    let first_record = record(&first, &live);
    held_once(&mut case.caps.held().runs, id.0, live);
    let owner = case.caps.held().owner(A);
    let ran = poll_until(Instant::now() + WAIT, || {
        case.caps.runs.read(owner, id, 0).expect("reads").ended
    });
    assert!(ran, "the run over the large folder ends");
    let granted = began.elapsed();
    let said = |id: RunId| {
        let out = case.caps.runs.read(owner, id, 0).expect("reads");
        (
            out.exit_code,
            String::from_utf8_lossy(&out.data).into_owned(),
        )
    };
    let as_first = said(id);
    let helpers = [request::REFUSED_EXIT, request::BROKEN_EXIT].map(i32::from);
    assert!(
        as_first.0.is_some_and(|code| !helpers.contains(&code)),
        "{as_first:?} is the program's own"
    );

    let began = Instant::now();
    case.stop(A, Run::from_kernel(id.0)).expect("stopped");
    let answered = began.elapsed();
    assert!(answered < AT_ONCE, "the stop took {answered:?}");
    assert!(first_record.exists(), "its release goes on");

    let (id, live) = started_in(&case, &other, STAND_IN, &["where.exe"]);
    let ran = poll_until(Instant::now() + WAIT, || {
        case.caps.runs.read(owner, id, 0).expect("reads").ended
    });
    let second = began.elapsed();
    let as_second = said(id);
    println!(
        "{FILES} files: made in {made:?}, grant and run {granted:?}, stop {answered:?}, second \
         agent ended after {second:?}, first one's release done by then {}, \
         {as_first:?} and {as_second:?}",
        !first_record.exists()
    );
    assert!(ran, "the second agent ends");
    assert_eq!(
        as_second, as_first,
        "the second agent runs as the first one did"
    );
    assert!(
        first_record.exists(),
        "the second agent ended after {second:?}, when the first one's release was done"
    );
    held_once(&mut case.caps.held().runs, id.0, live);
    case.stop(A, Run::from_kernel(id.0)).expect("stopped");

    fs::remove_dir_all(&case.worktree).expect("the worktree goes while it is gone through");
    settled(&case);
    println!("all done after {:?}", began.elapsed());
    assert!(!first_record.exists());
    assert_eq!((records(&case), case.leaves()), (0, (0, 0)));
}

/// Right after a stop answered, a worktree can be moved and the moved one removed, both while the
/// release still waits for its turn and while it goes through the files.
/// The release then ends with nothing left to do.
#[test]
fn a_worktree_can_be_moved_and_removed_right_after_a_stop() {
    const FILES: usize = 4_000;
    for waits in [true, false] {
        let case = Case::new();
        for file in 0..FILES {
            fs::write(case.worktree.join(format!("{file}.txt")), b"").expect("a file");
        }
        let (id, live) = started(&case, STAYS, &[]);
        granted(&case, &live);
        held_once(&mut case.caps.held().runs, id.0, live);
        let moved = case.worktree.with_file_name("moved");
        let gone = || {
            let began = Instant::now();
            assert_eq!(case.stop(A, Run::from_kernel(id.0)), Ok(()));
            let mut last = None;
            let done = poll_until(Instant::now() + WAIT, || {
                last = fs::rename(&case.worktree, &moved).err();
                last.is_none()
            });
            assert!(done, "waits {waits}: {last:?}");
            println!(
                "waits {waits}: moved {:?} after the stop, release done by then {}",
                began.elapsed(),
                case.caps.later.idle(Duration::ZERO)
            );
            fs::remove_dir_all(&moved).expect("the moved worktree goes");
        };
        if waits {
            let held = private::between_changes(WAIT, || {
                gone();
                assert!(!case.caps.later.idle(Duration::ZERO), "it goes on");
                Ok(())
            });
            held.expect("the turn");
        } else {
            gone();
        }
        settled(&case);
        assert!(!case.worktree.exists() && !moved.exists());
        assert_eq!((records(&case), case.leaves()), (0, (0, 0)));
    }
}

/// A SID as text, of an authority below 256.
fn sid_text(sid: &[u8]) -> String {
    let parts = sid[8..].as_chunks::<4>().0.iter();
    let parts: String = parts
        .map(|part| format!("-{}", u32::from_le_bytes(*part)))
        .collect();
    format!("S-{}-{}{parts}", sid[0], sid[7])
}

/// A file whose list names a run and may not be changed by this account: the run still ends, its
/// record stays and the owner is told of it, once, until the file is gone and a start of the host
/// finds nothing left.
#[test]
fn access_that_stays_is_told_once_and_tried_again_at_the_next_start() {
    let case = Case::new();
    let told = case.caps.layout.state_root().join("releases-told");
    let (id, live) = started(&case, STAYS, &[]);
    granted(&case, &live);
    let sandbox = live.installed.sandbox();
    let name = container_for(sandbox.project_root(), sandbox.agent_home());
    let file = case.worktree.join("held.txt");
    fs::write(&file, b"").expect("a file");
    let icacls = |args: &[&str]| {
        let done = Command::new("icacls.exe").arg(&file).args(args).output();
        let done = done.expect("icacls starts");
        assert!(done.status.success(), "{done:?}");
    };
    let owner = sid_text(&private::user_sid().expect("the account"));
    let (modify, read) = (
        format!("*{owner}:(M)"),
        format!("*{}:(R)", sid_text(&container(&live))),
    );
    let args = [
        "/inheritance:r",
        "/grant:r",
        &modify,
        &read,
        "*S-1-3-4:(RC)",
    ];
    icacls(&args);
    held_once(&mut case.caps.held().runs, id.0, live);

    assert_eq!(case.stop(A, Run::from_kernel(id.0)), Ok(()));
    settled(&case);
    assert_eq!(fs::read_to_string(&told).expect("told"), name);
    let kept = records(&case);
    assert!(kept > 0);
    assert_eq!(case.leaves(), (0, 0));
    sweep_leftovers(&case.caps.layout);
    assert_eq!(fs::read_to_string(&told).expect("told"), name);
    assert!(records(&case) > 0);

    fs::remove_file(&file).expect("the file goes");
    sweep_leftovers(&case.caps.layout);
    assert!(!told.exists());
    assert_eq!(records(&case), 0);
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
