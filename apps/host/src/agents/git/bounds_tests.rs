use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use kernel_processes::exec::{Containment, Runs, Said};
use landing::{Lease, Verb, Why};

use super::{WARNING_BYTES_MAX, passed_over};
use crate::agents::AgentCaps;
use crate::agents::tests::{Case, finished, git};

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
        why: Why::Reset,
        id: "0".repeat(32),
        identity: landing::engine_identity(),
    });
    assert!(moved.is_ok() && !held.cut(), "it waited for the pipe");
}

/// A warning of a folder left out counts when git cut it off or some of what it said was lost.
#[test]
fn a_warning_git_cut_or_lost_counts_as_a_folder_passed_over() {
    let said = |data: &[u8], whole| Said {
        data: data.to_vec(),
        whole,
    };
    let denied = b"warning: could not open directory 'a/': Permission denied\n";
    assert!(!passed_over(&said(denied, true)));
    assert!(passed_over(&said(denied, false)));
    let broken = b"warning: could not open directory 'a\nb/': Permission denied\n";
    assert!(!passed_over(&said(broken, true)));
    let other = b"warning: could not open directory 'a\nb/': Input/output error\n";
    assert!(passed_over(&said(other, true)));
    let mut long = denied.to_vec();
    long.resize(WARNING_BYTES_MAX, b'd');
    long.push(b'\n');
    assert!(passed_over(&said(&long, true)));
}
