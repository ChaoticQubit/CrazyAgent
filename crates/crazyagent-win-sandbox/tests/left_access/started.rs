use super::super::home_rows::{naming, to_junction};
use super::super::{
    Case, agent, boundary, case, entries, icacls, install, output, plain, ran, read_sddl, run,
    system, write_raw,
};
use super::{run_in_worktree, sid_of};
use crazyagent_win_sandbox::places::CAPABILITY;
use crazyagent_win_sandbox::profile::{Guard, Guarded};
use crazyagent_win_sandbox::request::REFUSED_EXIT;
use crazyagent_win_sandbox::wait::Wait;
use crazyagent_win_sandbox::{container_sid, private, release, release_left};
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const FAILING: &str = "CRAZYAGENT_TEST_FAILING";
/// Names a helper built from earlier code, which the costs are measured against.
const BEFORE: &str = "CRAZYAGENT_TEST_HELPER_BEFORE";
pub(super) const STOPPED_EXIT: i32 = 86;
const LONG: Duration = Duration::from_secs(120);
pub(super) const ENDS: [&str; 3] = ["/C", "exit", "0"];

/// Prints a line that shows in the log of a run whose rows all pass, too.
pub(super) fn say(line: &str) {
    let mut log = std::io::stderr();
    writeln!(log, "{line}").unwrap();
}

/// The helper that runs an agent of some profile and fails in the way `how` names.
pub(super) fn starting(profile: &Path, cwd: &Path, how: Option<&str>) -> Command {
    let mut helper = agent(profile, cwd, &system("cmd.exe"));
    helper.envs(how.map(|how| (FAILING, how)));
    helper
}

pub(super) fn succeeds(helper: Command) {
    let done = output(helper, &ENDS);
    assert!(done.status.success(), "{}", ran(&done));
    let told = String::from_utf8_lossy(&done.stderr).into_owned();
    for line in told.lines().filter(|line| line.contains("do not let")) {
        say(line);
    }
}

/// Has Windows pass the list of a folder on to all that lies below it once more, as it does for each change
/// by the path, and refuses when that changes one of some lists: they were not what Windows gives. A list
/// that is none of Windows' is put right by it, which shows that it looks. Inputs: the folder and what
/// lies below it, a file first.
pub(super) fn as_windows(folder: &Path, below: &[PathBuf]) {
    const GUESTS: &str = "*S-1-5-32-546";
    let passes = || {
        icacls(folder, &["/grant", &format!("{GUESTS}:(OI)(CI)(R)")]);
        icacls(folder, &["/remove:g", GUESTS]);
    };
    let lists = || -> Vec<String> { below.iter().map(|path| entries(path)).collect() };
    let marked = |sddl: &str| sddl.replacen("AI(", "ARAI(", 1);
    let (own, given) = (read_sddl(folder), lists());
    passes();
    let by_windows = lists();
    for ((path, given), by_windows) in below.iter().zip(&given).zip(&by_windows) {
        assert_eq!(given, by_windows, "{}", path.display());
    }
    write_raw(&below[0], &marked("D:AI(A;ID;FA;;;SY)(A;ID;FR;;;WD)"));
    assert_ne!(lists(), given);
    passes();
    assert_eq!(lists(), given, "Windows puts a wrong list right");
    if read_sddl(folder) != own {
        write_raw(folder, &marked(&own));
    }
    assert_eq!(read_sddl(folder), own);
}

/// Another agent beside the one of a case, which guards nothing, with a home of its own. Inputs: the
/// case, its container and the roots it reads and writes. Output: its profile.
pub(super) fn beside(case: &Case, container: &str, reads: &[&Path], writes: &Path) -> PathBuf {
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
pub(super) fn many(top: &Path, files: usize) -> Vec<PathBuf> {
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
    succeeds(starting(&case.profile, &case.project, None));
    let handed = lists();
    assert_ne!(handed, before);
    for (path, handed) in all.iter().zip(&handed) {
        say(&format!("{}: {handed}", path.display()));
    }
    as_windows(&case.project, &all);
    release(&case.profile, CONTAINER).unwrap();
    assert_eq!(lists(), before);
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
    let named = || {
        let named = sids.each_ref().map(|sid| naming(&all, sid));
        for (sid, named) in sids
            .iter()
            .zip(&named)
            .filter(|(_, named)| !named.is_empty())
        {
            let lacks = all.iter().filter(|path| !named.contains(path));
            for path in lacks.take(5) {
                let sid = super::super::container_sids::sid_text(sid);
                say(&format!(
                    "{} lacks {sid}: {}",
                    path.display(),
                    entries(path)
                ));
            }
        }
        named.map(|named| named.len())
    };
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

/// Keeps what runs beside a step going while it lives.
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
/// helper of earlier code and with this one, quiet and with every processor busy. All times are printed.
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
    let earlier = std::env::var_os(BEFORE).expect("the helper to measure against is named");
    for loaded in [false, true] {
        for (way, how) in [("before", Some(&earlier)), ("after", None)] {
            for (place, container, profile) in &others {
                let (own, others) = under(loaded, || {
                    std::thread::scope(|scope| {
                        let first =
                            scope.spawn(|| timed(by_helper(how, &case.profile, &case.project)));
                        let begun = Wait::lasting(LONG)
                            .answer(|| Ok::<_, ()>(record.exists().then_some(())));
                        assert_eq!(begun, Ok(Some(())), "the first one begins");
                        let cwd = if *container == APART {
                            project
                        } else {
                            &case.project
                        };
                        let other = timed(by_helper(how, profile, cwd));
                        (first.join().unwrap(), other)
                    })
                });
                say(&format!(
                    "start over 20,000 files, {way}, every processor busy {loaded}: {own:.2?}, and \
                     an agent of {place} started right after it {others:.2?}"
                ));
                release(profile, container).unwrap();
                release(&case.profile, FIRST).unwrap();
            }
        }
    }
}

/// The helper that takes its place for some starts, or this build's own.
fn by_helper(helper: Option<&std::ffi::OsString>, profile: &Path, cwd: &Path) -> Command {
    let own = starting(profile, cwd, None);
    let Some(path) = helper else { return own };
    let mut other = Command::new(path);
    other.args(own.get_args()).current_dir(cwd);
    other
}

/// The longest of the times a step takes that is done again and again while it is told to go on.
fn longest(goes: &AtomicBool, mut step: impl FnMut()) -> Duration {
    let mut most = Duration::ZERO;
    while goes.load(Ordering::Relaxed) {
        let began = Instant::now();
        step();
        most = most.max(began.elapsed());
        let pause = Wait::lasting(Duration::from_millis(20));
        assert_eq!(pause.answer(|| Ok::<Option<()>, ()>(None)), Ok(None));
    }
    most
}

/// How long an agent of another project takes to start and end beside a start over 20,000 files, with the
/// named helper and this build's in turn, each one first as often as the other, quiet and with every
/// processor busy. Printed for each start: its time, the big one's, its time with nothing beside it, and the
/// longest time that a small write took to reach the disk and that the turn took to come meanwhile.
#[test]
#[ignore = "measures for minutes, which every start of this user beside it holds up"]
fn what_an_agent_of_another_project_waits_beside_a_big_start() {
    const FIRST: &str = "crazyagent.test.started.big";
    const APART: &str = "crazyagent.test.started.beside-big";
    let earlier = std::env::var_os(BEFORE).expect("the helper to measure against is named");
    let case = case(FIRST);
    many(&case.project, 20_000);
    let apart = case.outside.join("project");
    fs::create_dir(&apart).unwrap();
    fs::write(apart.join("main.rs"), "main\r\n").unwrap();
    let other = beside(&case, APART, &[], &apart);
    let record = case.grants.join(format!("container-{FIRST}.grants"));
    let probe = case.outside.join("probe");
    let to_disk = || {
        let mut file = File::create(&probe).unwrap();
        file.write_all(&[7; 4096]).unwrap();
        file.sync_all().unwrap();
    };
    let turn = || private::between_changes(LONG, || Ok(())).unwrap();
    let timed = |helper: Command| {
        let began = Instant::now();
        let done = output(helper, &ENDS);
        let took = began.elapsed();
        assert!(done.status.success(), "{}", ran(&done));
        took.as_millis()
    };
    for (loaded, rounds) in [(false, 32), (true, 8)] {
        for round in 0..rounds {
            let mut codes = [("old", Some(&earlier)), ("new", None)];
            if round % 2 == 1 {
                codes.reverse();
            }
            for (code, helper) in codes {
                let goes = AtomicBool::new(true);
                let (alone, big, small, disk, turn) = under(loaded, || {
                    let alone = timed(by_helper(helper, &other, &apart));
                    release(&other, APART).unwrap();
                    std::thread::scope(|scope| {
                        let big =
                            scope.spawn(|| timed(by_helper(helper, &case.profile, &case.project)));
                        let begun = Wait::lasting(LONG)
                            .answer(|| Ok::<_, ()>(record.exists().then_some(())));
                        assert_eq!(begun, Ok(Some(())), "the big one begins");
                        let ends = Busy(&goes);
                        let disk = scope.spawn(|| longest(&goes, to_disk));
                        let waits = scope.spawn(|| longest(&goes, turn));
                        let small = timed(by_helper(helper, &other, &apart));
                        drop(ends);
                        let (disk, waits) = (disk.join().unwrap(), waits.join().unwrap());
                        (alone, big.join().unwrap(), small, disk, waits)
                    })
                });
                say(&format!(
                    "SPEED busy {loaded} round {round} {code}: small {small} big {big} alone {alone} \
                     disk {} turn {}",
                    disk.as_millis(),
                    turn.as_millis()
                ));
                release(&other, APART).unwrap();
                release(&case.profile, FIRST).unwrap();
            }
        }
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

/// What the program of [`releasing`] is asked for.
pub(super) const RELEASES: [&str; 3] = [
    "left_access::started::release_child",
    "--exact",
    "--nocapture",
];

/// A release in a process of its own, which takes [`RELEASES`] and ends well when the release did.
pub(super) fn releasing(profile: &Path, container: &str) -> Command {
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.env(RELEASED, format!("{}|{container}", plain(profile)));
    child
}

/// Releases in a process of its own, which fails as `how` says.
fn released_apart(profile: &Path, container: &str, how: &str) -> Output {
    let mut child = releasing(profile, container);
    child.env(FAILING, how);
    output(child, &RELEASES)
}

/// A folder in the project that its owner may not list, unless his account lists every folder, and a
/// release that is stopped while it has it open: the folder has all its own entries still, with one before
/// them that lets its owner list it, and the next release takes that one off.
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
    let listed = fs::read_dir(&shut).is_ok();
    let stopped = released_apart(&case.profile, CONTAINER, "listing");
    if listed {
        let rights = Command::new(system("whoami.exe"))
            .arg("/priv")
            .output()
            .unwrap();
        let rights = String::from_utf8_lossy(&rights.stdout).into_owned();
        let backup = rights
            .lines()
            .find(|line| line.contains("SeBackupPrivilege"));
        say(&format!("this account lists every folder: {backup:?}"));
        assert!(
            backup.is_some_and(|line| line.contains("Enabled")),
            "{rights}"
        );
        assert!(stopped.status.success(), "{}", ran(&stopped));
        assert_eq!(entries(&shut), own, "no entry was needed to list it");
        return;
    }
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

/// Gives an agent an entry of its own on one path, as the agent can on what it made. Inputs: the path,
/// its container and the rights.
fn own_entry(path: &Path, container: &str, rights: &str) {
    icacls(
        path,
        &["/grant", &format!("*{}:{rights}", sid_of(container))],
    );
}

fn records(case: &Case, container: &str) -> bool {
    let record = format!("container-{container}.grants");
    case.grants.join(record).exists()
}

/// One agent writes in a folder and has an entry of its own there, and another one guards that folder
/// afterwards, for reading only or hidden. The first one is released, then the other: the folder has
/// the list it had before all that.
#[test]
fn a_guard_never_brings_back_the_entry_of_an_agent_that_was_released() {
    const GUARDS: &str = "crazyagent.test.started.keeps";
    const WRITES: &str = "crazyagent.test.started.gone";
    for guard in [Guard::ReadOnly, Guard::Hidden] {
        let mut case = case(GUARDS);
        let context = case.project.join("context");
        case.base.guarded[0].guard = guard;
        install(&case, &case.base);
        let before = entries(&context);
        let writes = beside(&case, WRITES, &[], &case.project);
        succeeds(starting(&writes, &case.project, None));
        own_entry(&context, WRITES, "(OI)(CI)F");
        let every_agent = super::super::container_sids::sid_text(&CAPABILITY);
        icacls(&context, &["/grant", &format!("*{every_agent}:(R)")]);
        succeeds(starting(&case.profile, &case.project, None));
        let sid = sid_of(WRITES);
        let saved = fs::read_to_string(case.grants.join("protected.dacls")).unwrap();
        let bytes = container_sid(WRITES).unwrap();
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        assert!(saved.contains(&hex), "the guard found the entry: {saved}");

        release(&writes, WRITES).unwrap();
        let saved = fs::read_to_string(case.grants.join("protected.dacls")).unwrap();
        assert!(!saved.contains(&hex), "{saved}");
        assert!(!entries(&context).contains(&sid));
        release(&case.profile, GUARDS).unwrap();
        let after = entries(&context);
        assert!(
            !after.contains(&sid) && !after.contains(&every_agent),
            "{after}"
        );
        assert_eq!(after, before);
    }
}

/// The agent that wrote in the folder is there still when the guard of the other one ends: the folder
/// has every entry it had before the guard, that agent's own one, too.
#[test]
fn a_guard_that_ends_leaves_the_entry_of_an_agent_that_goes_on() {
    const GUARDS: &str = "crazyagent.test.started.ends";
    const WRITES: &str = "crazyagent.test.started.goes-on";
    let case = case(GUARDS);
    let context = case.project.join("context");
    let before = entries(&context);
    let writes = beside(&case, WRITES, &[], &case.project);
    succeeds(starting(&writes, &case.project, None));
    own_entry(&context, WRITES, "(OI)(CI)F");
    let with_it = entries(&context);
    assert!(with_it.contains(&sid_of(WRITES)), "{with_it}");
    succeeds(starting(&case.profile, &case.project, None));
    assert_ne!(entries(&context), with_it);
    release(&case.profile, GUARDS).unwrap();
    assert_eq!(entries(&context), with_it);
    release(&writes, WRITES).unwrap();
    assert_eq!(entries(&context), before);
}

/// The same when the other agent starts and is released while the release of the first one is still
/// going through the files, here one that came to its limit before the folder.
#[test]
fn a_guard_that_ends_beside_a_release_brings_back_no_entry() {
    const GUARDS: &str = "crazyagent.test.started.within";
    const WRITES: &str = "crazyagent.test.started.leaves";
    let case = case(GUARDS);
    many(&case.project, 300);
    let last = case.project.join("zz");
    fs::create_dir(&last).unwrap();
    let before = entries(&last);
    let mut profile = case.base.clone();
    profile.guarded = vec![Guarded {
        path: plain(&last),
        guard: Guard::ReadOnly,
    }];
    install(&case, &profile);
    let writes = beside(&case, WRITES, &[], &case.project);
    succeeds(starting(&writes, &case.project, None));
    own_entry(&last, WRITES, "(OI)(CI)F");
    let stopped = released_apart(&writes, WRITES, "endless");
    assert!(!stopped.status.success(), "{}", ran(&stopped));
    let sid = sid_of(WRITES);
    assert!(
        entries(&last).contains(&sid),
        "the release did not get there"
    );

    succeeds(starting(&case.profile, &case.project, None));
    say(&format!("guarded beside a release: {}", entries(&last)));
    release(&case.profile, GUARDS).unwrap();
    assert!(records(&case, WRITES));
    assert_eq!(entries(&last), before, "at the end of the guard");
    release(&writes, WRITES).unwrap();
    assert_eq!(entries(&last), before);
    assert!(!records(&case, WRITES));
}

/// A walk that comes to its limit: the agent does not start and its owner is told why and what to do; a
/// release says what is left and keeps its record, and the next one without so many files ends it.
#[test]
fn a_walk_without_end_refuses_the_start_and_keeps_the_record() {
    const CONTAINER: &str = "crazyagent.test.started.endless";
    let case = case(CONTAINER);
    let all = many(&case.project, 300);
    let sid = container_sid(CONTAINER).unwrap();
    let refused = output(
        starting(&case.profile, &case.project, Some("endless")),
        &ENDS,
    );
    let told = String::from_utf8_lossy(&refused.stderr).into_owned();
    say(&format!("at the limit: {told}"));
    assert_eq!(refused.status.code(), Some(i32::from(REFUSED_EXIT)));
    let last = told.trim_end().lines().last().unwrap();
    assert!(
        last.starts_with("crazyagent-win-boundary: agent not started: going through the files"),
        "{last}"
    );
    assert!(last.contains("start this agent again"), "{last}");
    let fullest = |told: &str| {
        let (_, folder) = told.split_once("the folder with the most is ").expect(told);
        folder.starts_with(&plain(&case.project))
            && told.contains("more than 100 files and folders")
    };
    assert!(fullest(last), "{last}");
    let some = naming(&all, &sid).len();
    assert!(some < all.len(), "{some}");

    succeeds(starting(&case.profile, &case.project, None));
    assert_eq!(naming(&all, &sid).len(), all.len());
    for _ in 0..2 {
        let stopped = released_apart(&case.profile, CONTAINER, "endless");
        let told = String::from_utf8_lossy(&stopped.stderr).into_owned();
        say(&format!("a release at the limit: {told}"));
        assert!(
            told.contains("Stays") && told.contains("most: Some"),
            "{told}"
        );
        assert!(records(&case, CONTAINER));
    }
    assert!(!naming(&all, &sid).is_empty());
    release(&case.profile, CONTAINER).unwrap();
    assert!(naming(&all, &sid).is_empty());
    assert!(!records(&case, CONTAINER));
}

/// An agent that wrote in the project starts again with the right to read it only, and no release
/// between: nothing it made with an entry of its own, or cut from the project, lets it write any more.
/// It does not start while that cannot be taken back.
#[test]
fn an_agent_that_may_only_read_from_now_on_writes_nowhere() {
    const CONTAINER: &str = "crazyagent.test.started.narrowed";
    const TO_LIST: u32 = 1;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let case = case(CONTAINER);
    let sid = sid_of(CONTAINER);
    let mut profile = case.base.clone();
    profile.guarded.clear();
    install(&case, &profile);
    succeeds(starting(&case.profile, &case.project, None));
    let [cut, own] = ["cut", "own.txt"].map(|name| case.project.join(name));
    fs::create_dir(&cut).unwrap();
    fs::write(&own, "own").unwrap();
    let owner = super::super::container_sids::sid_text(&private::user_sid().unwrap());
    write_raw(
        &cut,
        &format!("D:P(A;OICI;FA;;;{owner})(A;OICI;0x1301bf;;;{sid})"),
    );
    own_entry(&own, CONTAINER, "(M)");

    profile
        .write_roots
        .retain(|root| *root != plain(&case.project));
    profile.read_roots = vec![plain(&case.project)];
    install(&case, &profile);
    let mut asks = fs::OpenOptions::new();
    let asks = asks.access_mode(TO_LIST).share_mode(0);
    let holds = asks.custom_flags(BACKUP_SEMANTICS).open(&cut).unwrap();
    let refused = run(&case, &ENDS);
    let told = String::from_utf8_lossy(&refused.stderr).into_owned();
    say(&format!("while it cannot be taken back: {told}"));
    assert_eq!(refused.status.code(), Some(i32::from(REFUSED_EXIT)));
    let last = told.trim_end().lines().last().unwrap();
    assert!(
        last.starts_with("crazyagent-win-boundary: agent not started: ") && last.contains("cut"),
        "{last}"
    );
    drop(holds);

    for path in [&own, &cut.join("new.txt")] {
        let line = format!("echo more> {}", plain(path));
        let wrote = run(&case, &["/C", &line]);
        assert!(!wrote.status.success(), "{}", ran(&wrote));
    }
    assert_eq!(fs::read_to_string(&own).unwrap(), "own");
    assert!(!entries(&cut).contains(&sid), "{}", entries(&cut));
    let read = run(&case, &["/C", "type", &plain(&own)]);
    assert!(read.status.success(), "{}", ran(&read));
    release(&case.profile, CONTAINER).unwrap();
}

/// The same for a folder in the project that is guarded from the second start on.
#[test]
fn a_guard_that_comes_later_shuts_out_what_the_agent_made_there() {
    const CONTAINER: &str = "crazyagent.test.started.later";
    let case = case(CONTAINER);
    let mut profile = case.base.clone();
    let guarded = std::mem::take(&mut profile.guarded);
    install(&case, &profile);
    succeeds(starting(&case.profile, &case.project, None));
    let made = case.project.join("context").join("made.txt");
    fs::write(&made, "made").unwrap();
    own_entry(&made, CONTAINER, "(M)");

    profile.guarded = guarded;
    install(&case, &profile);
    let line = format!("echo more> {}", plain(&made));
    let wrote = run(&case, &["/C", &line]);
    assert!(!wrote.status.success(), "{}", ran(&wrote));
    assert_eq!(fs::read_to_string(&made).unwrap(), "made");
    let read = run(&case, &["/C", "type", &plain(&made)]);
    assert!(read.status.success(), "{}", ran(&read));
    release(&case.profile, CONTAINER).unwrap();
    assert!(!entries(&made).contains(&sid_of(CONTAINER)));
}
