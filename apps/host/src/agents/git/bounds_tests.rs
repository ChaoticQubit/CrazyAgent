use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use kernel_processes::exec::{Containment, Runs, Said};
use landing::{Lease, Verb};
use sdk::generated::agents::Provide as _;

use super::{passed_over, refuses_loss};
use crate::agents::AgentCaps;
use crate::agents::land::putback_tests::code;
use crate::agents::tests::{Case, PLUGIN, finished, git};

/// Longer than a git run with nothing to wait for takes on a busy machine.
const SOON: Duration = Duration::from_secs(20);

/// A case with a finished agent, its copy and the lease git reads that copy with.
fn copied() -> (Case, PathBuf, Lease) {
    let case = Case::new();
    let agent = finished(&case);
    let copy = case.worktree(&agent);
    let record = AgentCaps::record(&case.caps.held(), &agent.id).expect("the record");
    (case, copy, AgentCaps::lease(&record))
}

/// A case with a working copy that is no agent's, whose index git locks in its place, and its lease.
fn owned() -> (Case, PathBuf, Lease) {
    let case = Case::new();
    let path = case.project.join(".crazyagent/worktrees/own");
    let at = path.to_str().expect("a path");
    git(&case.project, &["worktree", "add", "-q", "--detach", at]);
    let gitdir = case.project.join(".git/worktrees/own");
    (case, path.clone(), Lease { gitdir, path })
}

#[cfg(target_os = "macos")]
fn pipe(at: &Path) {
    let made = Command::new("/usr/bin/mkfifo").arg(at).status();
    assert!(made.expect("mkfifo runs").success(), "{at:?}");
}

/// Puts a file of a size that takes no room on the disk.
fn sparse(at: &Path, bytes: u64) {
    fs::create_dir_all(at.parent().expect("a parent")).expect("its folder");
    let file = fs::File::create(at).expect("a file");
    file.set_len(bytes).expect("its length");
}

/// The files git reads whole, each of a size that is safe where nothing stops the run.
#[cfg(target_os = "macos")]
#[test]
fn a_git_run_that_takes_too_much_memory_is_stopped_whatever_file_it_reads() {
    const FILE: u64 = 700 << 20;
    const MOST: u64 = 96 << 20;
    let (case, copy, lease) = copied();
    for name in [".gitignore", "sub/.gitignore", "inner/.git/refs/heads/m"] {
        if name.starts_with("inner") {
            fs::create_dir_all(copy.join("inner/.git/objects")).expect("a folder");
            fs::create_dir_all(copy.join("inner/.git/refs")).expect("a folder");
            fs::write(copy.join("inner/.git/HEAD"), "ref: refs/heads/m\n").expect("a file");
        }
        let mut git = case.caps.git(&case.project);
        git.limits.memory = MOST;
        sparse(&copy.join(name), FILE);
        let began = Instant::now();
        let staged = git.stage_all(&lease);
        assert!(staged.is_err() && git.cut(), "{name} {staged:?}");
        assert!(began.elapsed() < SOON, "{name}");
        assert!(!lease.gitdir.join("index.lock").exists(), "{name}");
        fs::remove_file(copy.join(name)).expect("removed");
    }
    fs::remove_dir_all(copy.join("inner")).expect("removed");
    let mut git = case.caps.git(&case.project);
    git.limits.memory = MOST;
    git.stage_all(&lease).expect("an ordinary copy");
}

#[test]
fn a_run_without_input_has_its_input_ended() {
    let case = Case::new();
    let mut git = case.caps.git(&case.project);
    git.wait_max = SOON;
    let printed = git.told(&Verb::CatFileBatch, b"");
    assert_eq!(printed, Ok(Vec::new()));
}

#[test]
fn a_lock_that_was_there_before_the_run_stays() {
    let (case, _, lease) = owned();
    let mut git = case.caps.git(&case.project);
    git.settings(&lease).expect("the settings");
    let lock = lease.gitdir.join("index.lock");
    fs::write(&lock, "of another git\n").expect("a lock");
    git.wait_max = Duration::ZERO;
    git.stage_all(&lease).expect_err("no time");
    assert!(git.cut());
    let kept = fs::read_to_string(&lock);
    assert_eq!(kept.expect("the lock"), "of another git\n");
}

/// The process of the last run [`known`] started.
static STARTED: AtomicU32 = AtomicU32::new(0);

/// Says that the processes of a run all ended.
struct Ended;

impl Containment for Ended {
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        Ok(())
    }
}

fn known(command: &mut Command) -> io::Result<(Child, Option<Box<dyn Containment>>)> {
    let child = kernel_processes::spawn_gate::spawn(command)?;
    STARTED.store(child.id(), Ordering::SeqCst);
    Ok((child, Some(Box::new(Ended))))
}

#[test]
fn the_lock_of_the_hosts_own_git_goes_when_it_is_killed() {
    let (case, copy, lease) = owned();
    let mut git = case.caps.git(&case.project);
    git.settings(&lease).expect("the settings");
    let runs = Runs::contained(known);
    git.runs = &runs;
    git.wait_max = SOON;
    sparse(&copy.join("long.bin"), 1 << 40);
    let lock = lease.gitdir.join("index.lock");
    let taken = lock.clone();
    let staged = std::thread::scope(|scope| {
        scope.spawn(move || {
            let began = Instant::now();
            while !taken.exists() && began.elapsed() < SOON {
                std::thread::yield_now();
            }
            let started = STARTED.load(Ordering::SeqCst).cast_signed();
            let started = rustix::process::Pid::from_raw(started).expect("a process");
            let killed = rustix::process::kill_process(started, rustix::process::Signal::KILL);
            killed.expect("it still runs");
        });
        git.stage_all(&lease)
    });
    assert_eq!(staged, Err(super::FAILED));
    assert!(!git.cut(), "nothing stopped it for a limit");
    assert!(!lock.exists());
}

/// Says that the processes of a run did not all end.
struct Unended;

impl Containment for Unended {
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        Err("a process is left")
    }
}

fn unended(command: &mut Command) -> io::Result<(Child, Option<Box<dyn Containment>>)> {
    let child = kernel_processes::spawn_gate::spawn(command)?;
    Ok((child, Some(Box::new(Unended))))
}

#[test]
fn a_run_whose_end_is_not_confirmed_fails_and_keeps_its_lock() {
    let (case, copy, lease) = owned();
    let mut settled = case.caps.git(&case.project);
    settled.settings(&lease).expect("the settings");
    let runs = Runs::contained(unended);
    settled.runs = &runs;
    let head = settled.output(&Verb::Head);
    assert_eq!(head, Err(super::FAILED), "its answer is not taken");
    sparse(&copy.join("long.bin"), 1 << 40);
    settled.wait_max = Duration::from_secs(3);
    settled.stage_all(&lease).expect_err("cut");
    assert!(settled.cut());
    assert!(lease.gitdir.join("index.lock").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn a_branch_moves_or_is_refused_soon_where_its_log_is_a_pipe() {
    let case = Case::new();
    let mut held = case.caps.git(&case.project);
    held.wait_max = SOON;
    let head = git(&case.project, &["rev-parse", "HEAD"]);
    git(&case.project, &["branch", "agent/one"]);
    let next = git(
        &case.project,
        &["commit-tree", "-m", "n", "-p", &head, "HEAD^{tree}"],
    );
    let log = case.project.join(".git/logs/refs/heads/agent/one");
    fs::remove_file(&log).expect("the log");
    pipe(&log);
    let moved = held.run(&Verb::MoveBranch {
        branch: "agent/one".into(),
        new: next,
        old: head,
        why: landing::Why::Reset,
        id: "0".repeat(32),
        identity: landing::engine_identity(),
    });
    assert!(moved.is_ok() && !held.cut(), "it waited for the pipe");
}

/// Folders that refuse to be read, readable again once this goes.
struct Shut(Vec<PathBuf>);

impl Shut {
    fn new(root: &Path, names: &[String]) -> Self {
        let folders: Vec<PathBuf> = names.iter().map(|name| root.join(name)).collect();
        for folder in &folders {
            fs::create_dir(folder).expect("made");
            fs::write(folder.join("work.txt"), b"work\n").expect("written");
            fs::set_permissions(folder, fs::Permissions::from_mode(0o000)).expect("a mode");
        }
        Self(folders)
    }
}

impl Drop for Shut {
    fn drop(&mut self) {
        for folder in &self.0 {
            let _ = fs::set_permissions(folder, fs::Permissions::from_mode(0o700));
        }
    }
}

/// The failure of a copy git may not have read in full.
const UNREAD: &str = "agents_copy_unread";

fn warned(name: &str, why: &str) -> String {
    format!("warning: could not open directory '{name}': {why}\n")
}

fn whole(data: &str) -> Said {
    Said {
        data: data.as_bytes().to_vec(),
        whole: true,
    }
}

/// What git prints of a warning too long for it: the first 4,095 bytes and a line end.
fn cut(start: &str) -> String {
    let mut data = start.to_owned();
    assert!(data.len() < 4095);
    data.push_str(&"d".repeat(4095 - data.len()));
    data.push('\n');
    data
}

/// Many folders the owner may not read are passed over, wherever their warnings end.
#[test]
fn folders_closed_to_the_owner_are_shown_and_accepted_however_many_there_are() {
    let alike: Vec<String> = (0..100).map(|n| format!("f{n:06}")).collect();
    let mixed: Vec<String> = (0..300)
        .map(|n| format!("m{n:03}{}", "x".repeat(n * 7 % 23)))
        .collect();
    for names in [alike, mixed] {
        let case = Case::new();
        let agent = finished(&case);
        let _shut = Shut::new(&case.worktree(&agent), &names);
        let shown = case.caps.diff(PLUGIN, agent.id.clone(), 0);
        let tree = shown.expect("shown").tree;
        let done = case
            .caps
            .accept(PLUGIN, agent.id, tree, "agent: work".into());
        done.expect("accepted");
    }
}

/// A folder an agent names so that the sandbox alone refuses it is not passed over.
#[cfg(target_os = "macos")]
#[test]
fn a_folder_only_the_sandbox_refuses_is_not_passed_over() {
    let case = Case::new();
    let agent = finished(&case);
    let folder = case.worktree(&agent).join("a\u{200c}b");
    fs::create_dir(&folder).expect("made");
    fs::write(folder.join("work.txt"), b"work\n").expect("written");
    let shown = case.caps.diff(PLUGIN, agent.id, 0);
    assert_eq!(shown.map(|_| ()).map_err(code), Err(UNREAD.into()));
}

/// A path too long for git stays passed over under a folder named as a warning that was
/// passed over rightly.
#[test]
fn a_name_posing_as_another_warning_hides_no_folder() {
    use rustix::fs::{Mode, OFlags, mkdirat, open, openat};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let case = Case::new();
    let agent = finished(&case);
    let mut at = open(case.worktree(&agent), flags, Mode::empty()).expect("open");
    let deep = "x".repeat(240);
    let posing = "q': Permission denied\nwarning: y";
    for name in [posing].into_iter().chain([deep.as_str(); 18]) {
        mkdirat(&at, name, Mode::RWXU).expect("made");
        at = openat(&at, name, flags, Mode::empty()).expect("open");
    }
    let shown = case.caps.diff(PLUGIN, agent.id, 0);
    assert_eq!(shown.map(|_| ()).map_err(code), Err(UNREAD.into()));
}

/// Either way git says a folder's rights kept it out is passed over, where they keep the host
/// out too.
#[test]
fn a_folder_refused_for_its_rights_is_passed_over() {
    let (_case, copy, _) = copied();
    let names = ["a", "b\nc", "e\u{1b}f", "g?h", "i\u{1b}"];
    let _shut = Shut::new(&copy, &names.map(String::from));
    fs::create_dir(copy.join("open")).expect("made");
    fs::create_dir(copy.join("i\u{7f}")).expect("made");
    for why in ["Permission denied", "Operation not permitted"] {
        for name in ["a/", "b\nc/", "e?f/", "g?h/"] {
            assert!(
                !passed_over(&whole(&warned(name, why)), &copy),
                "{name:?} {why}"
            );
        }
        for name in ["open/", "gone/", "a", "i?/", "z?/"] {
            assert!(
                passed_over(&whole(&warned(name, why)), &copy),
                "{name:?} {why}"
            );
        }
    }
    let other = warned("a/", "Input/output error");
    assert!(passed_over(&whole(&other), &copy));
}

/// A warning git cut, or lost, counts as a folder passed over whatever the name in it reads as.
#[test]
fn a_warning_git_cut_or_lost_counts_as_a_folder_passed_over() {
    let (_case, copy, _) = copied();
    let _shut = Shut::new(&copy, &["a".into()]);
    fs::create_dir(copy.join("p")).expect("made");
    let denied = warned("a/", "Permission denied");
    let mut lost = whole(&denied);
    lost.whole = false;
    assert!(passed_over(&lost, &copy));

    let opening = "warning: could not open directory 'p/";
    let posed = warned("p/", "Permission denied");
    let last = format!("{opening}': Permission denied");
    let many = posed.repeat((4095 - last.len()) / posed.len() - 1);
    let pad = 4095 - many.len() - last.len();
    let filled = format!(
        "{many}{}",
        warned(&format!("p/{}", "d".repeat(pad)), "Permission denied")
    );
    assert_eq!(filled.len(), 4096);
    let cuts = [
        cut(&format!("{opening}b\nwarning: ")),
        cut(&format!("{opening}': Permission denied\nwarning: ")),
        filled,
        cut(opening),
    ];
    for data in cuts {
        for data in [
            data.clone(),
            format!("{}{data}{denied}", denied.repeat(100)),
        ] {
            assert!(passed_over(&whole(&data), &copy), "{data:?}");
        }
    }
}

/// The last `core.safecrlf` git lists holds, and only a false one or `warn` asks for no refusal.
#[test]
fn the_last_line_ending_safety_setting_holds() {
    let asks = |listed: &str| refuses_loss(listed.as_bytes());
    for value in ["true", "Yes", "on", "1", "nonsense"] {
        assert!(asks(&format!("core.safecrlf\n{value}\0")), "{value}");
    }
    assert!(asks("core.safecrlf\0"), "a key with no value");
    for value in ["false", "No", "off", "0", "", "Warn"] {
        assert!(!asks(&format!("core.safecrlf\n{value}\0")), "{value}");
    }
    assert!(!asks("core.autocrlf\ninput\0"));
    assert!(!asks("core.safecrlf\ntrue\0core.safecrlf\nwarn\0"));
    assert!(asks("core.safecrlf\nfalse\0core.safecrlf\ntrue\0"));
}
