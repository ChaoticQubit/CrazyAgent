use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::time::{Duration, Instant};

use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide as _};

use super::steps::acting;
use crate::agents::tests::{Case, PLUGIN, git, shown};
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

const UNCHECKED: &str = "agents_changes_unchecked";

#[test]
fn an_agent_that_keeps_writing_is_said_to_need_a_stop_and_goes_on_running() {
    let (case, agent) = running();
    let stale = shown(&case, &agent);
    let tree = case.worktree(&agent);
    fs::write(tree.join("later.txt"), "later\n").expect("a later file");
    let mut written = 0;
    let write = move |point: &str| {
        if point == "checking" {
            written += 1;
            fs::write(tree.join(format!("more-{written}.txt")), "more\n").expect("more");
        }
    };
    let refused = acting(write, || decided(&case, &agent, &stale));
    assert_eq!(refused, [failed(UNCHECKED), failed(UNCHECKED)]);
    assert_eq!(state(&case), "running");
}

#[test]
fn a_check_cut_at_its_limit_leaves_the_agent_running_and_its_index_free() {
    let (mut case, agent) = running();
    case.caps.check_within = Duration::from_secs(3);
    let stale = shown(&case, &agent);
    let tree = case.worktree(&agent);
    let endless = tree.join("endless.bin");
    let made = fs::File::create(&endless).and_then(|file| file.set_len(8 << 30));
    made.expect("a file git takes long to read");
    let began = Instant::now();
    let refused = case.caps.discard(PLUGIN, agent.id.clone(), stale);
    assert_eq!(refused.expect_err("refused"), failed(UNCHECKED));
    assert!(began.elapsed() < WAIT, "{:?}", began.elapsed());
    assert_eq!(state(&case), "running");
    fs::remove_file(endless).expect("removed");
    git(&tree, &["add", "-A"]);
}
