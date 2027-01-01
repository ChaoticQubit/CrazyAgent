use super::super::home_rows::{naming, to_junction};
use super::super::{
    Case, agent, boundary, case, entries, icacls, output, plain, ran, run, system, write_raw,
};
use super::{run_in_worktree, sid_of};
use crazyagent_win_sandbox::wait::Wait;
use crazyagent_win_sandbox::{container_sid, private, release, release_left};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const FAILING: &str = "CRAZYAGENT_TEST_FAILING";
/// Has Windows hand a root's entry on, as it does for a list that is set by its path.
const BY_WINDOWS: &str = "windows";
const STOPPED_EXIT: i32 = 86;
const LONG: Duration = Duration::from_secs(120);
const ENDS: [&str; 3] = ["/C", "exit", "0"];

/// Prints a line that shows in the log of a run whose rows all pass, too.
fn say(line: &str) {
    let mut log = std::io::stderr();
    writeln!(log, "{line}").unwrap();
}

/// The helper that runs an agent of some profile, its handing on left to Windows when `how` says so.
fn starting(profile: &Path, cwd: &Path, how: Option<&str>) -> Command {
    let mut helper = agent(profile, cwd, &system("cmd.exe"));
    helper.envs(how.map(|how| (FAILING, how)));
    helper
}

fn succeeds(helper: Command) {
    let done = output(helper, &ENDS);
    assert!(done.status.success(), "{}", ran(&done));
}

/// Another agent beside the one of a case, which guards nothing, with a home of its own. Inputs: the
/// case, its container and the roots it reads and writes. Output: its profile.
fn beside(case: &Case, container: &str, reads: &[&Path], writes: &Path) -> PathBuf {
    let home = case.home.with_file_name(format!("home-of-{container}"));
    fs::create_dir(&home).unwrap();
    let mut profile = case.base.clone();
    profile.container = container.into();
    profile.read_roots = reads.iter().map(|path| plain(path)).collect();
    profile.write_roots = vec![plain(writes), plain(&home)];
    profile.guarded.clear();
    let path = case.profile.with_file_name(format!("{container}.profile"));
    fs::write(&path, profile.encode().unwrap()).unwrap();
    path
}

/// Makes files in folders of a hundred. Inputs: the folder they come in and how many. Output: them.
fn many(top: &Path, files: usize) -> Vec<PathBuf> {
    const IN_ONE: usize = 100;
    let folders: Vec<PathBuf> = (0..files / IN_ONE)
        .map(|folder| top.join(format!("folder-{folder}")))
        .collect();
    std::thread::scope(|scope| {
        for some in folders.chunks(folders.len().div_ceil(8)) {
            scope.spawn(move || {
                for folder in some {
                    fs::create_dir(folder).unwrap();
                    for file in 0..IN_ONE {
                        fs::write(folder.join(format!("{file}.txt")), "x").unwrap();
                    }
                }
            });
        }
    });
    let in_one = |folder: &PathBuf| {
        let folder = folder.clone();
        (0..IN_ONE).map(move |file| folder.join(format!("{file}.txt")))
    };
    folders.iter().flat_map(in_one).collect()
}

/// A start gives every file and folder below a root the list Windows would, entry by entry and in the
/// same order: also one with entries of its own, a read-only one and one below a folder that takes
/// nothing from above, and what a junction leads to keeps its list.
#[test]
fn what_a_start_hands_on_is_what_windows_would() {
    const CONTAINER: &str = "crazyagent.test.started.same";
    let (case, mut all) = run_in_worktree(CONTAINER);
    let src = case.project.join("state").join("worktree").join("src");
    let owner = super::super::container_sids::sid_text(&private::user_sid().unwrap());
    let [alone, deep, link] = ["alone", r"deep\er\est", "link"].map(|name| src.join(name));
    fs::create_dir(&alone).unwrap();
    write_raw(&alone, &format!("D:P(A;OICI;FA;;;{owner})"));
    fs::create_dir_all(&deep).unwrap();
    fs::create_dir(&link).unwrap();
    let elsewhere = case.outside.join("elsewhere.txt");
    fs::write(&elsewhere, "elsewhere").unwrap();
    to_junction(&link, &plain(&case.outside)).unwrap();
    let files = [
        alone.join("inside.txt"),
        deep.join("below.txt"),
        src.join("own.txt"),
        src.join("fixed.txt"),
    ];
    for file in &files {
        fs::write(file, "x").unwrap();
    }
    icacls(&files[2], &["/grant", "*S-1-5-32-545:(R)"]);
    let mut marks = fs::metadata(&files[3]).unwrap().permissions();
    marks.set_readonly(true);
    fs::set_permissions(&files[3], marks).unwrap();
    all.extend(files);
    all.extend([alone, deep, elsewhere, case.outside.clone()]);

    let lists = || -> Vec<String> { all.iter().map(|path| entries(path)).collect() };
    let before = lists();
    let given = [None, Some(BY_WINDOWS)].map(|how| {
        succeeds(starting(&case.profile, &case.project, how));
        let given = lists();
        release(&case.profile, CONTAINER).unwrap();
        assert_eq!(lists(), before, "{how:?}");
        given
    });
    let [handed, by_windows] = given;
    assert_ne!(handed, before);
    for ((path, handed), by_windows) in all.iter().zip(&handed).zip(&by_windows) {
        say(&format!("{}: {handed}", path.display()));
        assert_eq!(handed, by_windows, "{}", path.display());
    }
}

/// A start that was stopped when its root had the entry and nothing below it yet is finished by the
/// next one, though that finds the root as it wants it.
#[test]
fn a_start_stopped_before_its_files_have_the_entry_is_finished_by_the_next() {
    const CONTAINER: &str = "crazyagent.test.started.stopped";
    let (case, below) = run_in_worktree(CONTAINER);
    let sid = container_sid(CONTAINER).unwrap();
    let (file, worktree) = (&below[2..3], &below[4..]);
    let stopped = output(
        starting(&case.profile, &case.project, Some("stopped")),
        &ENDS,
    );
    assert_eq!(
        stopped.status.code(),
        Some(STOPPED_EXIT),
        "{}",
        ran(&stopped)
    );
    assert_eq!(naming(worktree, &sid), worktree);
    assert!(
        naming(file, &sid).is_empty(),
        "nothing is handed on while other agents wait"
    );

    let read = run(&case, &["/C", "type", &plain(&file[0])]);
    assert!(read.status.success(), "{}", ran(&read));
    assert_eq!(naming(&below, &sid), below);
    release(&case.profile, CONTAINER).unwrap();
    assert!(naming(&below, &sid).is_empty());
}

/// Two agents start at the same moment in one project, and one starts while the other one's access is
/// taken back. Each has its entry on every file as long as it should, and no file keeps one.
#[test]
fn agents_that_start_and_end_together_keep_their_entries() {
    const ONE: &str = "crazyagent.test.started.one";
    const OTHER: &str = "crazyagent.test.started.other";
    const ROUNDS: usize = 3;
    let case = case(ONE);
    let all = many(&case.project, 4_000);
    let other = beside(&case, OTHER, &[], &case.project);
    let sids = [ONE, OTHER].map(|name| container_sid(name).unwrap());
    let named = || sids.each_ref().map(|sid| naming(&all, sid).len());
    for round in 0..ROUNDS {
        std::thread::scope(|scope| {
            for profile in [&case.profile, &other] {
                scope.spawn(|| succeeds(starting(profile, &case.project, None)));
            }
        });
        assert_eq!(named(), [all.len(); 2], "round {round}");
        release(&other, OTHER).unwrap();
        assert_eq!(named(), [all.len(), 0], "round {round}");
        std::thread::scope(|scope| {
            scope.spawn(|| succeeds(starting(&other, &case.project, None)));
            scope.spawn(|| release(&case.profile, ONE).unwrap());
        });
        assert_eq!(named(), [0, all.len()], "round {round}");
        release(&other, OTHER).unwrap();
        assert_eq!(named(), [0, 0], "round {round}");
    }
}

/// While an agent starts over 20,000 files, whoever asks for a turn gets one within seconds, however
/// long the start takes.
#[test]
#[ignore = "measures how long a turn takes, which every start of this user beside it holds up"]
fn a_start_over_many_files_keeps_nobody_waiting_for_a_turn() {
    const SOON: Duration = Duration::from_secs(3);
    let case = case("crazyagent.test.started.turns");
    many(&case.project, 20_000);
    let began = Instant::now();
    let mut helper = boundary(&case).args(ENDS).spawn().unwrap();
    let (mut turns, mut longest) = (0, Duration::ZERO);
    loop {
        let between = Wait::lasting(Duration::from_millis(50));
        if between.answer(|| helper.try_wait()).unwrap().is_some() {
            break;
        }
        let asked = Instant::now();
        private::between_changes(LONG, || Ok(())).unwrap();
        longest = longest.max(asked.elapsed());
        turns += 1;
    }
    say(&format!(
        "a start over 20,000 files took {:.2?}; of {turns} turns asked for meanwhile the slowest \
         came after {longest:.2?}",
        began.elapsed()
    ));
    assert!(helper.wait().unwrap().success());
    assert!(turns > 1);
    assert!(longest < SOON, "{longest:?}");
}

/// Keeps every processor busy while it lives.
struct Busy<'a>(&'a AtomicBool);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// Does a step with the machine as it is or with every processor busy.
fn under<T>(loaded: bool, step: impl FnOnce() -> T) -> T {
    let busy = AtomicBool::new(loaded);
    std::thread::scope(|scope| {
        let _ends = Busy(&busy);
        for _ in 0..std::thread::available_parallelism().unwrap().get() {
            scope.spawn(|| {
                while busy.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        step()
    })
}

/// What a start costs over a worktree of 20,000 files: the agent itself, another one in a project of
/// its own and another one in the same project, each started as soon as the first one begins, with the
/// handing on left to Windows and without, quiet and with every processor busy. All times are printed.
/// An agent of another project does not wait for the first one's files.
#[test]
#[ignore = "measures for minutes, which every start of this user beside it holds up"]
fn what_a_start_over_many_files_costs_it_and_the_ones_beside_it() {
    const FIRST: &str = "crazyagent.test.started.cost";
    const APART: &str = "crazyagent.test.started.apart";
    const SAME: &str = "crazyagent.test.started.same.project";
    let (case, _) = run_in_worktree(FIRST);
    let worktree = case.project.join("state").join("worktree");
    many(&worktree, 20_000);
    let small = case.project.join("state").join("small");
    let apart = case.outside.join("project").join("worktree");
    for folder in [&small, &apart] {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join("main.rs"), "main\r\n").unwrap();
    }
    let project = apart.parent().unwrap();
    let others = [
        (
            "another project",
            APART,
            beside(&case, APART, &[project], &apart),
        ),
        (
            "the same project",
            SAME,
            beside(&case, SAME, &[&case.project], &small),
        ),
    ];
    let record = case.grants.join(format!("container-{FIRST}.grants"));
    let timed = |helper: Command| {
        let began = Instant::now();
        succeeds(helper);
        began.elapsed()
    };
    for loaded in [false, true] {
        let mut waited = Vec::new();
        for (way, how) in [("before", Some(BY_WINDOWS)), ("after", None)] {
            for (place, container, profile) in &others {
                let (own, others) = under(loaded, || {
                    std::thread::scope(|scope| {
                        let first =
                            scope.spawn(|| timed(starting(&case.profile, &case.project, how)));
                        let begun = Wait::lasting(LONG)
                            .answer(|| Ok::<_, ()>(record.exists().then_some(())));
                        assert_eq!(begun, Ok(Some(())), "the first one begins");
                        let cwd = if *container == APART {
                            project
                        } else {
                            &case.project
                        };
                        let other = timed(starting(profile, cwd, how));
                        (first.join().unwrap(), other)
                    })
                });
                say(&format!(
                    "start over 20,000 files, {way}, every processor busy {loaded}: {own:.2?}, and \
                     an agent of {place} started right after it {others:.2?}"
                ));
                if *container == APART {
                    waited.push(others);
                }
                release(profile, container).unwrap();
                release(&case.profile, FIRST).unwrap();
            }
        }
        assert!(loaded || waited[1] < waited[0], "{waited:?}");
    }
}

const RELEASED: &str = "CRAZYAGENT_TEST_RELEASED";

/// The program of [`a_release_stopped_while_it_lists_a_folder_keeps_the_folders_list`]: a release that
/// its variables have stop.
#[test]
fn release_child() {
    if let Ok(line) = std::env::var(RELEASED) {
        let (profile, container) = line.split_once('|').unwrap();
        release(Path::new(profile), container).unwrap();
    }
}

fn released_apart(case: &Case, container: &str) -> Output {
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .env(RELEASED, format!("{}|{container}", plain(&case.profile)))
        .env(FAILING, "listing");
    output(
        child,
        &[
            "left_access::started::release_child",
            "--exact",
            "--nocapture",
        ],
    )
}

/// A folder in the project that its owner may not list, and a release that is stopped while it has it
/// open: the folder has all its own entries still, with one before them that lets its owner list it,
/// and the next release takes that one off.
#[test]
fn a_release_stopped_while_it_lists_a_folder_keeps_the_folders_list() {
    const CONTAINER: &str = "crazyagent.test.started.listing";
    let case = case(CONTAINER);
    let sid = sid_of(CONTAINER);
    succeeds(starting(&case.profile, &case.project, None));
    let shut = case.project.join("shut");
    fs::create_dir(&shut).unwrap();
    fs::write(shut.join("kept.txt"), "kept").unwrap();
    let owner = super::super::container_sids::sid_text(&private::user_sid().unwrap());
    write_raw(
        &shut,
        &format!("D:P(A;;0x1f01fe;;;{owner})(A;OICI;FA;;;SY)(A;OICI;FR;;;LS)"),
    );
    let own = entries(&shut);
    assert!(fs::read_dir(&shut).is_err(), "its owner may not list it");

    let stopped = released_apart(&case, CONTAINER);
    assert_eq!(
        stopped.status.code(),
        Some(STOPPED_EXIT),
        "{}",
        ran(&stopped)
    );
    let left = entries(&shut);
    say(&format!("own list {own}, after the stop {left}"));
    let (flags, listed) = own.split_at(own.find('(').unwrap());
    assert!(left.starts_with(flags) && left.ends_with(listed), "{left}");
    assert_eq!(left.matches('(').count(), own.matches('(').count() + 1);

    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(entries(&shut), own);
    assert!(!entries(&case.project).contains(&sid));
}

/// Two agents in one project, one of which guards a folder the other one only writes in. That one is
/// released first; the release of the guarding one then still gives the folder its own list back.
#[test]
fn a_guarded_folder_gets_its_list_back_when_another_agent_left_it_first() {
    const GUARDS: &str = "crazyagent.test.started.guards";
    const WRITES: &str = "crazyagent.test.started.writes";
    let case = case(GUARDS);
    let context = case.project.join("context");
    let paths = [&case.project, &context];
    let before = paths.map(|path| entries(path));
    let writes = beside(&case, WRITES, &[], &case.project);
    succeeds(starting(&writes, &case.project, None));
    succeeds(starting(&case.profile, &case.project, None));
    let guarded = entries(&context);
    for container in [GUARDS, WRITES] {
        assert!(guarded.contains(&sid_of(container)), "{guarded}");
    }
    release(&writes, WRITES).unwrap();
    release(&case.profile, GUARDS).unwrap();
    assert_eq!(paths.map(|path| entries(path)), before);
}

/// An agent whose record lies behind thousands of other files of the grants folder is released all the
/// same.
#[test]
fn a_record_among_thousands_of_other_files_is_found() {
    const CONTAINER: &str = "crazyagent.test.started.found";
    const OTHERS: usize = 5_000;
    let case = case(CONTAINER);
    for file in 0..OTHERS {
        fs::write(case.grants.join(format!("a-{file}")), "").unwrap();
    }
    succeeds(starting(&case.profile, &case.project, None));
    let sid = container_sid(CONTAINER).unwrap();
    let project = std::slice::from_ref(&case.project);
    assert_eq!(naming(project, &sid).len(), 1);
    assert!(release_left(&case.grants, LONG).unwrap().is_empty());
    assert!(naming(project, &sid).is_empty());
}
