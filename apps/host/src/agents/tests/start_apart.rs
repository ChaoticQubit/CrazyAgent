use std::collections::BTreeMap;
use std::fs;
use std::time::Duration;

use kernel_sandbox::policy::AgentAccess;
use sdk::Refusal;
use sdk::generated::agents::{Agent, Provide as _};

use super::raise::{at, raise, worked};
use super::terminal::opened;
use super::{Case, PLUGIN};
use crate::agents::land::steps::{Calls, while_others_wait};
use crate::agents::terminal::Action;

/// How many folders are in the copies of these rows.
const FOLDERS: usize = 400;

/// Fewer things than there are folders in those copies.
const FEW: usize = 100;

/// What a start does whose length a copy or a program decides, by the names it is counted by.
const LONG: [&str; 4] = ["look through", "carry", "find program", "end"];

/// The things of [`LONG`] that were done while other agents waited.
fn long(calls: &Calls) -> BTreeMap<&'static str, usize> {
    println!("{calls:?}");
    assert!(calls.values().sum::<usize>() < FEW, "{calls:?}");
    let named = calls.iter().filter(|(kind, _)| LONG.contains(*kind));
    named.map(|(kind, count)| (*kind, *count)).collect()
}

/// An agent that worked confined at a level in a copy with many folders, whose project now gives
/// its agents Full access.
fn before_full(access: AgentAccess) -> (Case, Agent) {
    let (case, saved) = at(access);
    let agent = worked(&case, "mkdir many");
    for folder in 0..FOLDERS {
        let folder = case.worktree(&agent).join(format!("many/{folder}"));
        fs::create_dir_all(folder).expect("a folder");
    }
    raise(&case, &saved);
    (case, agent)
}

#[test]
fn a_start_looks_through_a_copy_and_ends_a_run_while_other_agents_can_be_looked_at() {
    for access in [AgentAccess::OwnBranch, AgentAccess::Sandboxed] {
        let (case, agent) = before_full(access);
        for turn in ["started", "started again"] {
            let again = || case.caps.restart(PLUGIN, agent.id.clone());
            let (done, calls) = while_others_wait(again);
            done.expect("started");
            assert_eq!(long(&calls), BTreeMap::new(), "{access:?} {turn}");
            case.printed(&agent, "looked-2");
        }
        let (done, calls) = while_others_wait(|| case.caps.stop(PLUGIN, agent.id.clone()));
        done.expect("stopped");
        assert_eq!(long(&calls), BTreeMap::new(), "{access:?} stopped");
    }
}

#[test]
fn a_start_that_cannot_look_through_a_copy_in_time_is_refused_and_changes_nothing() {
    for access in [AgentAccess::OwnBranch, AgentAccess::Sandboxed] {
        let (mut case, agent) = before_full(access);
        let usual = case.caps.git_limits.change_within;
        case.caps.git_limits.change_within = Duration::ZERO;
        let git = case.worktree(&agent).join(".git");
        let config = || fs::read(git.join("config")).or_else(|_| fs::read(&git));
        let had = config().expect("a git folder");
        let refused = case.caps.restart(PLUGIN, agent.id.clone());
        let unsafe_copy = Refusal::Failed {
            code: "agents_copy_unsafe".into(),
        };
        assert_eq!(refused.expect_err("refused"), unsafe_copy, "{access:?}");
        assert_eq!(config().expect("the git folder"), had, "{access:?}");
        case.caps.git_limits.change_within = usual;
        let again = case.caps.restart(PLUGIN, agent.id.clone());
        again.expect("started");
        case.printed(&agent, "looked-2");
    }
}

#[test]
fn a_project_shell_ends_while_agents_can_be_looked_at() {
    let case = Case::new();
    let shell = || Action::Shell {
        project: "p1".into(),
        rows: 24,
        cols: 80,
    };
    let id = opened(&case, shell());
    let (closed, calls) = while_others_wait(|| case.caps.terminal(Action::Close { id }));
    closed.expect("closed");
    assert_eq!(long(&calls), BTreeMap::new(), "one shell");
    opened(&case, shell());
    let (closed, calls) = while_others_wait(|| case.caps.close(true));
    closed.expect("closed");
    assert_eq!(long(&calls), BTreeMap::new(), "the host");
}
