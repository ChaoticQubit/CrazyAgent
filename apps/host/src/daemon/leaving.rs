//! The bound on how long a stopping host may take once it no longer serves.

use std::time::Duration;

#[cfg(unix)]
use crate::agents::AgentCaps;
#[cfg(unix)]
use crate::sdk_install::Installs;

/// How long a stop waits for running work to end on its own before the host ends it.
const END_WORK_AFTER: Duration = Duration::from_secs(5);

/// How long it then waits for the host to finish before it leaves regardless.
const LEAVE_AFTER: Duration = Duration::from_secs(10);

/// Bounds the rest of a stop from a thread of its own, which no blocked work delays: work
/// still running after [`END_WORK_AFTER`] is ended with everything the host started, and a
/// host still there after [`LEAVE_AFTER`] more exits. What a cut leaves is what a crash
/// leaves, which the next host finishes or removes. Input: the exit of a host cut off.
///
/// # Errors
///
/// When the thread cannot start.
pub(super) fn bound(cut: i32) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("host-leaving".to_owned())
        .spawn(move || {
            std::thread::sleep(END_WORK_AFTER);
            #[cfg(unix)]
            crate::git_remote::end_started();
            std::thread::sleep(LEAVE_AFTER);
            eprintln!("host_left_unfinished");
            std::process::exit(cut);
        })?;
    Ok(())
}

/// Ends the agents, project shells and sign-ins of a host that stops without the owner's
/// word, so each agent's record says it stopped. Inputs: the agents, none on a host without
/// them, and the count that refuses new work first.
#[cfg(unix)]
pub(super) fn end_agents(agents: Option<&AgentCaps>, installs: &Installs) {
    let ended = installs.leave(|| agents.map_or(Ok(()), AgentCaps::leave));
    if let Err(refusal) = ended {
        eprintln!("host_agents_not_ended {refusal:?}");
    }
}

#[cfg(all(test, unix))]
mod tests {
    use sdk::generated::agents::Provide as _;

    use super::end_agents;
    use crate::agents::tests::{Case, PLUGIN};
    use crate::sdk_install::{Installs, Task};

    #[test]
    fn a_host_that_leaves_ends_its_agents_records_it_and_takes_no_new_work() {
        let case = Case::new();
        let agents = case.restarted();
        agents
            .start(PLUGIN, "p1".into(), "claude-code".into(), "wait".into())
            .expect("started");
        let installs = Installs::default();
        end_agents(Some(&agents), &installs);
        assert_eq!(agents.running(), Some(0));
        let listed = agents.list(PLUGIN, "p1".into(), 0).expect("listed");
        assert_eq!(listed.items[0].state, "stopped");
        assert!(installs.begin(Task::Landings).is_none());
    }

    #[test]
    fn a_host_that_leaves_takes_no_new_work_when_an_end_is_not_confirmed() {
        let mut case = Case::new();
        let agents = case.never_confirming();
        agents
            .start(PLUGIN, "p1".into(), "claude-code".into(), "wait".into())
            .expect("started");
        let installs = Installs::default();
        end_agents(Some(agents), &installs);
        assert!(installs.begin(Task::Landings).is_none());
    }
}
