use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use sdk::generated::agents::{Agent, Provide as _};

use super::super::large::tests::{changed, code, read};
use super::LOCKED;
use crate::agents::tests::{Case, PLUGIN, shown};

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
