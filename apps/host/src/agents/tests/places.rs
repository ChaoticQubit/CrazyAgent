use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use kernel_processes::exec::{Owner, RUNS_MAX};
use sdk::generated::agents::{Agent, Provide as _};

use super::{Case, PLUGIN, shown, told};
use crate::agents::{LIVE_MAX, terminal::Action};
use crate::poll_support::poll_until;

const LONG: Duration = Duration::from_secs(60);

/// An agent of the case that made a file of its own and ended.
fn ended(case: &Case) -> Agent {
    let agent = case.start().expect("started");
    let over = || {
        let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("a list");
        let found = listed.items.iter().find(|one| one.id == agent.id);
        found.is_some_and(|one| one.state != "running")
    };
    assert!(poll_until(Instant::now() + LONG, over), "it ends");
    agent
}

fn opens_a_shell(case: &Case) {
    let shell = Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    };
    let id = super::terminal::opened(case, shell);
    case.caps.terminal(Action::Close { id }).expect("closed");
}

/// Takes places in the table the agents share with git and the sign-ins. Input: how many.
fn taken(case: &Case, places: usize) {
    let quick = Path::new("/usr/bin/true");
    for owner in 0..places {
        let owner = Owner(1_000 + u64::try_from(owner).expect("small"));
        let mut command = Command::new(quick);
        let run = case.caps.runs.start(owner, &mut command, quick, false);
        run.expect("a place");
    }
}

/// However many agents ended and wait to be decided on, an agent and a shell start, and the ones
/// whose output went are still read, accepted and discarded.
#[test]
fn agents_that_ended_keep_no_agent_and_no_shell_from_starting() {
    let case = Case::new();
    case.fake(
        "claude",
        "#!/bin/sh\nread -r task\necho made > \"$$.txt\"\n",
    );
    taken(&case, RUNS_MAX - LIVE_MAX - 1);
    let all: Vec<Agent> = (0..LIVE_MAX + 2).map(|_| ended(&case)).collect();
    assert!(case.caps.held().live.len() <= LIVE_MAX);
    let output = |agent: &Agent| case.caps.output(PLUGIN, agent.id.clone(), 0);
    assert!(output(&all[LIVE_MAX + 1]).is_ok(), "the last is kept");
    assert_eq!(told(output(&all[0])), "agents_not_running");
    let tree = shown(&case, &all[0]);
    let accepted = case
        .caps
        .accept(PLUGIN, all[0].id.clone(), tree, "agent: work".into());
    accepted.expect("accepted");
    let tree = shown(&case, &all[1]);
    let discarded = case.caps.discard(PLUGIN, all[1].id.clone(), tree);
    discarded.expect("discarded");
    opens_a_shell(&case);
}

/// The places of the owner's shells are no agent's, so a full table of agents opens a shell.
#[test]
fn a_shell_opens_when_every_place_of_the_agents_is_taken() {
    let case = Case::new();
    taken(&case, RUNS_MAX);
    let quick = Path::new("/usr/bin/true");
    let full = case
        .caps
        .runs
        .start(Owner(9_999), &mut Command::new(quick), quick, false);
    assert!(full.is_err(), "no place is left");
    opens_a_shell(&case);
}
