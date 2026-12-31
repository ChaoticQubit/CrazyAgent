use std::fs;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use sdk::generated::agents::{Agent, Provide as _};

use super::super::large::tests::{changed, code, read};
use super::{LOCKED, is_left};
use crate::agents::git::Limits;
use crate::agents::tests::{Case, PLUGIN, shown};
use crate::agents::writer::since_boot;

/// Puts a lock where the git of an agent's copy leaves one. Output: its path.
fn lock_left(case: &Case, agent: &Agent) -> PathBuf {
    let folder = case.project.join(".git/worktrees").join(&agent.id);
    let lock = folder.join("index.lock");
    fs::write(&lock, "").expect("a lock");
    lock
}

#[test]
fn a_lock_a_stopped_agents_git_left_goes_and_the_owners_own_stays() {
    let (mut case, agent, tree, copy) = changed();
    let left = lock_left(&case, &agent);
    let owners = case.project.join(".git/index.lock");
    fs::write(&owners, "").expect("a lock");
    let discarded = || case.caps.discard(PLUGIN, agent.id.clone(), tree.clone());
    assert_eq!(code(discarded()), LOCKED, "it was taken just now");
    assert!(left.exists());
    case.caps.git_limits.lock_left = Duration::ZERO;
    assert_eq!(shown(&case, &agent), tree);
    assert!(!left.exists() && owners.exists());
    let left = lock_left(&case, &agent);
    let discarded = case.caps.discard(PLUGIN, agent.id.clone(), tree);
    discarded.expect("discarded");
    assert!(!left.exists() && !copy.exists() && owners.exists());
    case.caps
        .restore(PLUGIN, agent.id.clone())
        .expect("restored");
    assert_eq!(read(&copy.join(".env")), "KEY=mine\n");
}

/// Longer than a git that writes an index and waits for nobody holds its lock.
const EDITING: Duration = Duration::from_secs(7);

#[test]
fn the_lock_of_a_commit_whose_editor_is_open_stays() {
    let (case, agent, tree, copy) = changed();
    let lock = lock_left(&case, &agent);
    let (_open, closed) = mpsc::channel::<()>();
    assert!(closed.recv_timeout(EDITING).is_err());
    let discarded = case.caps.discard(PLUGIN, agent.id.clone(), tree);
    assert_eq!(code(discarded), LOCKED);
    assert!(lock.exists() && copy.exists());
}

#[test]
fn a_lock_is_left_after_an_hour_or_a_restart_of_the_computer() {
    let minutes = |count: u64| Duration::from_secs(count * 60);
    let hour = Limits::default().lock_left;
    let day = minutes(24 * 60);
    for (age, up, left) in [(5, day, false), (59, day, false), (60, day, true)] {
        assert_eq!(is_left(minutes(age), up, hour), left, "{age}");
    }
    assert!(is_left(minutes(30), minutes(20), hour));
    assert!(!is_left(minutes(10), minutes(20), hour));
    assert!(since_boot() > Duration::ZERO);
}

#[test]
fn a_lock_beside_a_running_agent_stays_and_is_told_of() {
    let mut case = Case::new();
    case.caps.git_limits.lock_left = Duration::ZERO;
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let lock = lock_left(&case, &agent);
    let read = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    assert_eq!(code(read), LOCKED);
    assert!(lock.exists());
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    case.caps.unlocked_for(&agent.id).expect("looked at");
    assert!(!lock.exists());
}
