use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use sdk::generated::agents::{Agent, Provide as _};

use super::super::large::tests::{SOON, changed, code, read};
use super::LOCKED;
use crate::agents::tests::{Case, PLUGIN, finished};

/// The index lock of an agent's own git folder.
fn lock_of(case: &Case, agent: &Agent) -> PathBuf {
    let folder = case.project.join(".git/worktrees").join(&agent.id);
    folder.join("index.lock")
}

#[test]
fn a_lock_a_stopped_agents_git_left_goes_and_the_owners_own_stays() {
    let (case, agent, tree, copy) = changed();
    let (left, owners) = (lock_of(&case, &agent), case.project.join(".git/index.lock"));
    fs::write(&left, "").expect("a lock");
    fs::write(&owners, "").expect("a lock");
    let until = Instant::now() + SOON;
    let now = loop {
        match case.caps.diff(PLUGIN, agent.id.clone(), 0) {
            Ok(diff) => break diff.tree,
            Err(refused) => {
                assert_eq!(code::<()>(Err(refused)), LOCKED);
                assert!(Instant::now() < until, "the lock stays");
            }
        }
    };
    assert_eq!(now, tree);
    assert!(!left.exists());
    assert!(owners.exists());
    assert_eq!(read(&copy.join(".env")), "KEY=mine\n");
}

#[test]
fn a_lock_beside_a_running_agent_stays_and_is_told_of() {
    let case = Case::new();
    let agent = finished(&case);
    let lock = lock_of(&case, &agent);
    fs::write(&lock, "").expect("a lock");
    let past = std::time::SystemTime::now() - Duration::from_secs(60);
    let file = fs::File::options().write(true).open(&lock).expect("open");
    file.set_modified(past).expect("older");
    let read = case.caps.diff(PLUGIN, agent.id.clone(), 0);
    assert_eq!(code(read), LOCKED);
    assert!(lock.exists());
}
