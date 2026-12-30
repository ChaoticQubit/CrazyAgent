use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::time::{Duration, Instant};

use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide as _};

use super::steps::acting;
use crate::agents::tests::{Case, PLUGIN, shown};
use crate::poll_support::poll_until;

const WAIT: Duration = Duration::from_secs(60);

/// An agent that has written its files and still runs.
fn running() -> (Case, Agent) {
    let case = Case::new();
    let agent = case.start().expect("started");
    case.made(&agent, "added.txt");
    (case, agent)
}

fn state(case: &Case) -> String {
    let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("agents");
    listed.items[0].state.clone()
}

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

/// Accepts and then discards what was shown. Output: both refusals.
fn decided(case: &Case, agent: &Agent, tree: &str) -> [Refusal; 2] {
    let accept = case.caps.accept(
        PLUGIN,
        agent.id.clone(),
        tree.to_owned(),
        "agent: work".into(),
    );
    let discard = case.caps.discard(PLUGIN, agent.id.clone(), tree.to_owned());
    [accept.expect_err("refused"), discard.expect_err("refused")]
}

#[test]
fn a_decision_on_files_that_changed_leaves_the_running_agent_running() {
    let (case, agent) = running();
    let stale = shown(&case, &agent);
    fs::write(case.worktree(&agent).join("later.txt"), "later\n").expect("a later file");
    let moved = failed("agents_changes_moved");
    assert_eq!(decided(&case, &agent, &stale), [moved.clone(), moved]);
    assert_eq!(state(&case), "running");
}

#[test]
fn files_written_between_the_check_and_the_stop_are_said_to_have_stopped_the_agent() {
    for discarding in [false, true] {
        let (case, agent) = running();
        let tree = shown(&case, &agent);
        let late = case.worktree(&agent).join("late.txt");
        let write = {
            let late = late.clone();
            move |point: &str| {
                if point == "stopping" {
                    fs::write(&late, "late\n").expect("a late file");
                }
            }
        };
        let refused = acting(write, || match discarding {
            true => case.caps.discard(PLUGIN, agent.id.clone(), tree.clone()),
            false => case
                .caps
                .accept(PLUGIN, agent.id.clone(), tree.clone(), "agent: work".into())
                .map(drop),
        });
        assert_eq!(
            refused.expect_err("refused"),
            failed("agents_changes_moved_after_stop"),
            "{discarding}"
        );
        assert_eq!(state(&case), "stopped");
        assert!(late.is_file());
    }
}

#[test]
fn an_agent_that_ended_by_itself_is_neither_checked_twice_nor_stopped() {
    let case = Case::new();
    case.fake(
        "claude",
        "#!/bin/sh\nread -r task\nprintf 'new\\n' > added.txt\n",
    );
    let agent = case.start().expect("started");
    case.made(&agent, "added.txt");
    assert!(poll_until(Instant::now() + WAIT, || state(&case) != "running"));
    let tree = shown(&case, &agent);
    let passed = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&passed);
    let done = acting(
        move |point: &str| seen.borrow_mut().push(point.to_owned()),
        || case.caps.discard(PLUGIN, agent.id.clone(), tree),
    );
    done.expect("discarded");
    let checked = passed.borrow().iter().any(|point| point == "stopping");
    assert!(!checked, "{:?}", passed.borrow());
}
