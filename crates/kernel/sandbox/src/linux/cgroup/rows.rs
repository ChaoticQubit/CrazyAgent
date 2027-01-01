use super::*;
use crate::linux::launch::LinuxSandbox;
use crate::linux::launch::own_git_rows::Site;
use crate::poll_support::poll_until;
use crate::profile::command::Sandbox;
use crate::settings::LinuxSupervisor;
use kernel_processes::exec::{End, Owner, RunId, Runs, Spawn};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;

mod terminal;

const OWNER: Owner = Owner(1);

const WAIT: Duration = Duration::from_secs(20);

/// How soon after the engine is killed what it left running must be gone.
const KILLED_TIME: Duration = Duration::from_secs(5);

/// The row [`a_killed_engine_leaves_no_process_of_a_run`] starts again as the engine it kills, and
/// the variable that hands that engine its launch.
const ENGINE_ROW: &str = "linux::cgroup::rows::a_killed_engine_leaves_no_process_of_a_run";
const ENGINE_LAUNCH: &str = "CRAZYAGENT_ROW_LAUNCH";

/// Starts a process that has left its run in every way a program can: twice forked, so its parent
/// is gone, in a session and group of its own, under another name, with its stdio closed and the
/// stop signals ignored. It writes its number to `detached.pid` once it is there.
const DETACH: &str = r#"
perl -mPOSIX -e '
    my $middle = fork() // exit 1;
    if (!$middle) {
        if (!fork()) {
            POSIX::setsid() > 0 or POSIX::_exit(1);
            $SIG{$_} = "IGNORE" for qw(HUP INT TERM QUIT);
            close STDIN; close STDOUT; close STDERR;
            open(my $file, ">", "detached.part") or POSIX::_exit(1);
            print $file "$$\n"; close $file;
            rename "detached.part", "detached.pid";
            exec { "/bin/sleep" } "kworker/0:1", "120";
        }
        POSIX::_exit(0);
    }
    waitpid($middle, 0);
'
"#;

/// Starts a process that has left its run as the one of [`DETACH`] has and counts in the file
/// `beat` for as long as it lives, which tells it is there from outside a process namespace too.
const BEATING: &str = r#"
perl -mPOSIX -e '
    exit 0 if fork();
    POSIX::setsid() > 0 or POSIX::_exit(1);
    POSIX::_exit(0) if fork();
    $SIG{$_} = "IGNORE" for qw(HUP INT TERM QUIT);
    close STDIN; close STDOUT; close STDERR;
    for (my $count = 1; ; $count++) {
        open(my $file, ">", "beat.part") or POSIX::_exit(1);
        print $file "$count\n"; close $file;
        rename "beat.part", "beat";
        select(undef, undef, undef, 0.05);
    }
'
"#;

/// A script that goes to a folder, does `first`, starts the process of [`DETACH`] there and then
/// waits to be ended.
fn detaching(folder: &Path, first: &str) -> String {
    let folder = folder.display();
    format!("cd '{folder}' || exit 9\n{first}\n{DETACH}\nwhile :; do sleep 60; done")
}

/// Takes every right on the files of the run's own control group away, then on its folder, and with
/// `above` on the group it was made in; it writes a line to `changed` for each that it could.
fn spoil(above: bool) -> String {
    let more = r#""$parent/cgroup.procs" "$parent""#;
    format!(
        r#"
own="{MOUNT}$(sed -n 's/^0:://p' /proc/self/cgroup)"; parent="${{own%/*}}"
for path in "$own/cgroup.kill" "$own/cgroup.events" "$own/cgroup.procs" "$own" {}; do
    if chmod 000 "$path" 2>/dev/null; then echo "$path"; fi
done > changed
"#,
        if above { more } else { "" }
    )
}

/// A group of this row's own below the one the rows run in, so that what a run does to it reaches
/// no other row.
fn beneath() -> PathBuf {
    here().unwrap().join(format!("rows-{}", std::process::id()))
}

/// The group these rows run in, which a session of a user service manager gives and the hosted
/// runner is given before its rows start. A computer without one proves nothing here.
fn delegated() -> PathBuf {
    let here = here().expect("the unified control group tree places this process");
    let made = Group::made(&here);
    let group = made.unwrap_or_else(|error| {
        panic!("these rows need a control group of this user's: {here:?}: {error}")
    });
    group.end(FIRE_TIME).unwrap();
    assert!(!group.path.exists());
    println!("the rows make their groups in {}", here.display());
    here
}

/// One process, told from a later one of the same number by when it started.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct Process {
    number: u32,
    started: u64,
}

impl Process {
    /// Input: a process number. Output: the process, or none when it has ended.
    fn now(number: u32) -> Option<Self> {
        let stat = fs::read_to_string(format!("/proc/{number}/stat")).ok()?;
        let after = stat.rsplit_once(") ")?.1;
        let words: Vec<&str> = after.split(' ').collect();
        if matches!(words[0], "Z" | "X") {
            return None;
        }
        let started = words[19].parse().unwrap();
        Some(Self { number, started })
    }

    /// The process a launch detached. Input: the folder it wrote its number in.
    fn detached(folder: &Path) -> Self {
        let file = folder.join("detached.pid");
        assert!(poll_until(Instant::now() + WAIT, || file.exists()));
        let number = fs::read_to_string(file).unwrap().trim().parse().unwrap();
        Self::now(number).expect("the detached process runs")
    }

    fn runs(self) -> bool {
        Self::now(self.number) == Some(self)
    }

    fn group(self) -> PathBuf {
        own(&fs::read_to_string(format!("/proc/{}/cgroup", self.number)).unwrap()).unwrap()
    }
}

/// A site with the launch of an agent in a worktree of its own and that of one with no call
/// supervisor in the project, both under the Landlock helper alone.
struct Case {
    site: Site,
    launch: LinuxSandbox,
    plain: LinuxSandbox,
    copy: PathBuf,
}

impl Case {
    fn new() -> Self {
        let site = Site::new();
        let as_in = LinuxSandbox::detect_among(
            site.agent(),
            &crate::linux::launch::helper_beside_engine().unwrap(),
            &[],
        )
        .unwrap()
        .supervise(LinuxSupervisor::On, Some(&site.root.join("data")));
        assert!(as_in.supervision().is_some(), "no call supervisor here");
        let (launch, copy) = site.confined(&as_in);
        let plain = LinuxSandbox::assembled(site.agent(), launch.backend().clone(), None, None);
        Self {
            site,
            launch,
            plain,
            copy,
        }
    }

    /// The two launches, each with the folder it starts in and one it may make files in.
    fn both(&self) -> [(&LinuxSandbox, &Path, PathBuf); 2] {
        [
            (&self.launch, &self.copy, self.copy.clone()),
            (&self.plain, &self.site.project, self.site.root.join("tmp")),
        ]
    }

    fn wrapped(&self, launch: &LinuxSandbox, folder: &Path, script: &str) -> Command {
        let mut harness = Command::new("/bin/bash");
        harness.args(["-c", script]).current_dir(folder);
        launch.wrap(&harness).unwrap()
    }

    fn agent(&self, script: &str) -> Command {
        self.wrapped(&self.launch, &self.copy, script)
    }

    fn start(&self, runs: &Runs, command: &mut Command) -> RunId {
        runs.start(OWNER, command, self.launch.launcher(), true)
            .unwrap()
    }
}

/// Everything a run printed, once it has ended.
fn printed(runs: &Runs, run: RunId) -> String {
    let mut text = Vec::new();
    let ended = poll_until(Instant::now() + WAIT, || {
        let read = runs.read(OWNER, run, text.len() as u64).unwrap();
        text.extend_from_slice(&read.data);
        read.ended
    });
    let text = String::from_utf8_lossy(&text).into_owned();
    assert!(ended, "{text}");
    text
}

#[test]
fn a_detached_process_of_a_landlock_run_ends_at_stop() {
    let here = delegated();
    let case = Case::new();
    for (launch, folder, written) in case.both() {
        let script = detaching(&written, "");
        let runs = Runs::contained(contained);
        let run = case.start(&runs, &mut case.wrapped(launch, folder, &script));
        let detached = Process::detached(&written);
        let group = detached.group();
        assert_eq!(group.parent(), Some(here.as_path()));
        assert!(is_run_group(&group));
        let asked = Instant::now();
        assert_eq!(runs.kill(OWNER, run), Ok(End::Whole));
        let took = asked.elapsed();
        println!("the stop took {took:?}");
        assert!(!detached.runs(), "a confirmed stop left {detached:?}");
        assert!(took < FIRE_TIME, "{took:?}");
        assert!(!group.exists());
    }
}

/// A run that took every right on its control group's files away ends whole at the stop, and the
/// next run gets a group beside it. Under the call supervisor it changes none of them.
#[test]
fn a_run_ends_whole_whatever_it_does_to_the_files_of_its_control_group() {
    delegated();
    let case = Case::new();
    let within = beneath();
    fs::create_dir(&within).unwrap();
    let below: Spawn = |command| contained_below(command, Some(&beneath()));
    for ((launch, folder, written), spoiled) in case.both().into_iter().zip([0, 6]) {
        let runs = Runs::contained(below);
        let script = detaching(&written, &spoil(true));
        let run = case.start(&runs, &mut case.wrapped(launch, folder, &script));
        let detached = Process::detached(&written);
        let group = detached.group();
        assert_eq!(group.parent(), Some(within.as_path()));
        let changed = fs::read_to_string(written.join("changed")).unwrap();
        assert_eq!(changed.lines().count(), spoiled, "{changed}");
        assert_eq!(runs.kill(OWNER, run), Ok(End::Whole));
        assert!(!detached.runs(), "a confirmed stop left {detached:?}");
        let left = fs::symlink_metadata(&group).unwrap_err();
        assert_eq!(left.kind(), io::ErrorKind::NotFound);
        Group::made(&within).unwrap().end(FIRE_TIME).unwrap();
    }
    fs::remove_dir(&within).unwrap();
}

/// A stop that cannot confirm the end of a run says so, and the run's watcher goes on until the
/// group is empty and gone.
#[test]
fn a_watcher_stays_until_the_end_of_its_group_is_confirmed() {
    delegated();
    let case = Case::new();
    let runs = Runs::contained(contained);
    let run = case.start(&runs, &mut case.agent(&detaching(&case.copy, "")));
    let detached = Process::detached(&case.copy);
    let group = detached.group();
    let below = group.join("below");
    fs::create_dir(&below).unwrap();
    assert_eq!(runs.kill(OWNER, run), Ok(End::Unconfirmed));
    assert!(!detached.runs() && group.exists());
    fs::remove_dir(&below).unwrap();
    assert!(poll_until(Instant::now() + WAIT, || !group.exists()));
}

#[test]
fn a_harness_that_ends_by_itself_leaves_no_process_it_detached() {
    delegated();
    let case = Case::new();
    let runs = Runs::contained(contained);
    let script = format!("{DETACH}\nuntil [ -e go ]; do sleep 0.05; done; echo gone");
    let run = case.start(&runs, &mut case.agent(&script));
    let detached = Process::detached(&case.copy);
    let group = detached.group();
    fs::write(case.copy.join("go"), "").unwrap();
    assert_eq!(printed(&runs, run), "gone\n");
    assert!(poll_until(Instant::now() + WAIT, || {
        runs.end(OWNER, run) != Ok(End::Open)
    }));
    assert_eq!(runs.end(OWNER, run), Ok(End::Whole));
    assert!(!detached.runs() && !group.exists());
}

/// The engine half of [`a_killed_engine_leaves_no_process_of_a_run`]: starts the launch it was
/// handed as the engine does and waits to be killed. Input: the launch, as a list of its folder,
/// its program and its arguments.
fn be_the_engine(launch: &str) {
    let words: Vec<String> = serde_json::from_str(launch).unwrap();
    let [folder, program, args @ ..] = words.as_slice() else {
        panic!("a launch has a folder and a program");
    };
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(folder)
        .env_remove(ENGINE_LAUNCH);
    let runs = Runs::contained(contained);
    let run = runs
        .start(OWNER, &mut command, Path::new(program), true)
        .unwrap();
    printed(&runs, run);
}

#[test]
fn a_killed_engine_leaves_no_process_of_a_run() {
    if let Ok(launch) = std::env::var(ENGINE_LAUNCH) {
        return be_the_engine(&launch);
    }
    delegated();
    let case = Case::new();
    for (launch, folder, written) in case.both() {
        let script = detaching(&written, &spoil(false));
        killed_engine(&case.wrapped(launch, folder, &script), folder, &written);
    }
}

/// Starts a launch in an engine of its own, kills that engine and waits until nothing of the run is
/// left. Inputs: the launch, the folder it starts in and the one it writes in.
fn killed_engine(launch: &Command, folder: &Path, written: &Path) {
    let words: Vec<&str> = [folder.as_os_str(), launch.get_program()]
        .into_iter()
        .chain(launch.get_args())
        .map(|word| word.to_str().unwrap())
        .collect();
    let env: BTreeMap<OsString, OsString> = launch
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
        .collect();
    let mut engine = Command::new(std::env::current_exe().unwrap());
    engine
        .args(["--exact", ENGINE_ROW, "--nocapture"])
        .env_clear()
        .envs(env)
        .env(ENGINE_LAUNCH, serde_json::to_string(&words).unwrap())
        .stdin(Stdio::null());
    let mut engine = spawn_gate::spawn(&mut engine).unwrap();
    let detached = Process::detached(written);
    let group = detached.group();
    let made_by = format!("crazyagent-run-{}-", engine.id());
    let named = group.file_name().unwrap().to_str().unwrap();
    assert!(named.starts_with(&made_by), "{named}");
    engine.kill().unwrap();
    engine.wait().unwrap();
    let killed = Instant::now();
    let gone = poll_until(killed + KILLED_TIME, || !detached.runs() && !group.exists());
    println!("the run was gone {:?} after its engine", killed.elapsed());
    assert!(gone, "{detached:?} outlived its engine by {KILLED_TIME:?}");
}

#[test]
fn ending_a_run_ends_no_process_outside_it() {
    delegated();
    let case = Case::new();
    let runs = Runs::contained(contained);
    let mut beside = Command::new("/bin/sleep");
    beside.arg("120");
    let mut beside = spawn_gate::spawn(&mut beside).unwrap();
    let bystander = Process::now(beside.id()).unwrap();
    let script = format!("{DETACH}\nwhile :; do sleep 60; done");
    let other = case.start(&runs, &mut case.wrapped(&case.launch, &case.copy, &script));
    let kept = Process::detached(&case.copy);
    fs::remove_file(case.copy.join("detached.pid")).unwrap();
    let ended = case.start(&runs, &mut case.agent(&script));
    let detached = Process::detached(&case.copy);
    assert_ne!(kept.group(), detached.group());
    assert_eq!(runs.kill(OWNER, ended), Ok(End::Whole));
    assert!(!detached.runs());
    assert!(kept.runs(), "another run's process ended with it");
    assert!(bystander.runs(), "a process of no run ended with it");
    assert_eq!(runs.kill(OWNER, other), Ok(End::Whole));
    assert!(!kept.runs() && bystander.runs());
    beside.kill().unwrap();
    beside.wait().unwrap();
}

#[test]
fn a_run_cannot_leave_its_control_group() {
    let here = delegated();
    let case = Case::new();
    let runs = Runs::contained(contained);
    let script = format!(
        r#"
{DETACH}
own="{MOUNT}$(sed -n 's/^0:://p' /proc/self/cgroup)"
case "$own" in '{here}'/crazyagent-run-*) echo "in a group";; *) echo "in $own";; esac
for group in '{here}' "$own"; do
    if (echo 0 > "$group/cgroup.procs") 2>/dev/null; then echo "moved to $group"; fi
    if mkdir "$group/below" 2>/dev/null; then echo "made a group below $group"; fi
    if rmdir "$group" 2>/dev/null; then echo "removed $group"; fi
done
env | grep CRAZYAGENT_RUN_GROUP
perl -e '
    my $made = syscall({clone3}, 0, 0);
    print "clone3 ", ($made == -1 ? 0 + $! : "ran"), "\n";
'
perl -e 'my $child = fork(); exit 7 if !$child; waitpid($child, 0); print "fork ", $? >> 8, "\n"'
echo done
"#,
        here = here.display(),
        clone3 = libc::SYS_clone3,
    );
    let run = case.start(&runs, &mut case.agent(&script));
    let expected = format!("in a group\nclone3 {}\nfork 7\ndone\n", libc::ENOSYS);
    assert_eq!(printed(&runs, run), expected);
    assert_eq!(runs.kill(OWNER, run), Ok(End::Whole));
}

/// Where no control group can be made an agent of its own worktree does not start, as its stop
/// could leave a process, and any other run starts and is not said to have ended whole.
#[test]
fn an_agent_of_no_control_group_does_not_start() {
    let ungrouped: Spawn = |command| contained_below(command, None);
    let case = Case::new();
    let runs = Runs::contained(ungrouped);
    let mut agent = case.agent("echo started > started");
    let refused = runs.start(OWNER, &mut agent, case.launch.launcher(), true);
    assert!(refused.is_err(), "{refused:?}");
    assert!(!case.copy.join("started").exists());
    let script = "echo here; while :; do sleep 60; done";
    let run = case.start(
        &runs,
        &mut case.wrapped(&case.plain, &case.site.project, script),
    );
    assert!(poll_until(Instant::now() + WAIT, || {
        runs.read(OWNER, run, 0).unwrap().data == b"here\n"
    }));
    assert_eq!(runs.kill(OWNER, run), Ok(End::Untold));
}

/// The stop of an agent installed as the host installs it ends a process that left its session. A
/// control group's end is confirmed; under a process namespace, which ends with its first process,
/// nothing confirms it, and the stop does not say that it was.
#[test]
fn the_stop_of_an_installed_agent_ends_what_it_detached() {
    delegated();
    let site = Site::new();
    let (installed, copy) = site.agent_installed();
    let runs = Runs::contained(contained);
    let script = format!("{BEATING}\nwhile :; do sleep 60; done");
    let mut command = site.wrapped(&installed, &copy, &script);
    let start = start_of(&command, HELPER_NAME);
    println!("the agent starts {start:?}");
    let told = match start {
        Start::Alone(_) => End::Whole,
        Start::Nested => End::Untold,
        Start::Bare => panic!("an agent starts through the helper"),
    };
    let run = runs
        .start(OWNER, &mut command, installed.launcher(), true)
        .unwrap();
    let beat = || fs::read(copy.join("beat")).unwrap_or_default();
    let changes =
        |from: Vec<u8>, within: Duration| poll_until(Instant::now() + within, || beat() != from);
    assert!(changes(Vec::new(), WAIT) && changes(beat(), WAIT));
    let end = runs.kill(OWNER, run);
    let gone = || !changes(beat(), Duration::from_millis(500));
    match told {
        End::Whole => assert!(gone(), "a confirmed stop left a process"),
        _ => assert!(poll_until(Instant::now() + WAIT, gone)),
    }
    assert_eq!(end, Ok(told));
}

#[test]
fn a_helper_whose_group_is_gone_or_not_named_starts_no_harness() {
    let here = delegated();
    let case = Case::new();
    let mut command = case.agent("echo started");
    let group = Group::made(&here).unwrap();
    let gone = group.path.clone();
    group.end(FIRE_TIME).unwrap();
    for given in [gone, here, PathBuf::new()] {
        command.env(RUN_GROUP, &given).stdin(Stdio::null());
        let ran = spawn_gate::collected(&mut command).unwrap();
        assert_eq!(ran.status.code(), Some(3), "{given:?}");
        assert!(ran.stdout.is_empty(), "{given:?}");
    }
}
