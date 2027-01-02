use super::terminal::{opened, typed};
use super::unconfirmed::unconfirming;
use super::*;
use crate::agents::terminal::Action;
use kernel_processes::exec::Runs;
use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use rustix::process::{Pid, Signal, kill_process};

pub(crate) const DETACH: &str = r#"/usr/bin/perl -mPOSIX -e '
    my $middle = fork() // exit 1;
    if (!$middle) {
        if (!fork()) {
            POSIX::setsid() > 0 or POSIX::_exit(1);
            close STDIN; close STDOUT; close STDERR;
            open(my $file, ">", "detached.part") or POSIX::_exit(1);
            print $file "$$\n"; close $file;
            rename "detached.part", "detached.pid";
            exec "/bin/sleep", "60";
        }
        POSIX::_exit(0);
    }
    waitpid($middle, 0);
    select(undef, undef, undef, 0.01) until -e "detached.pid";
'"#;

/// A process the test's own run detached, named by the pid it wrote and ended on drop if
/// that pid still names it.
pub(crate) struct Detached {
    pid: i32,
    unique: u64,
}

impl Detached {
    pub(crate) fn written(folder: &Path) -> Self {
        let file = folder.join("detached.pid");
        assert!(poll_until(Instant::now() + WAIT, || file.exists()));
        let pid = fs::read_to_string(file)
            .expect("the pid")
            .trim()
            .parse()
            .expect("a pid");
        Self::of(pid)
    }

    /// A running process of the row's own, by its number.
    pub(crate) fn of(pid: i32) -> Self {
        let unique = crazyagent_macos_fs::process_ids(pid)
            .expect("the detached process is running")
            .unique;
        Self { pid, unique }
    }

    pub(crate) fn pid(&self) -> i32 {
        self.pid
    }

    pub(crate) fn running(&self) -> bool {
        crazyagent_macos_fs::process_ids(self.pid).is_some_and(|now| now.unique == self.unique)
    }

    pub(crate) fn assert_ends(&self) {
        assert!(
            poll_until(Instant::now() + Duration::from_secs(10), || !self.running()),
            "the detached process {} outlived its run",
            self.pid
        );
    }
}

impl Drop for Detached {
    fn drop(&mut self) {
        if self.running()
            && let Some(pid) = Pid::from_raw(self.pid)
        {
            let _ = kill_process(pid, Signal::KILL);
        }
    }
}

fn detaching(then: &str) -> (Case, Agent) {
    let case = Case::new();
    let script = format!("#!/bin/sh\nread -r task\n{DETACH}\necho ready\n{then}\n");
    case.fake("claude", &script);
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    (case, agent)
}

#[test]
fn stopping_an_agent_ends_a_process_it_detached() {
    let (case, agent) = detaching("while read -r line; do :; done");
    let detached = Detached::written(&case.worktree(&agent));
    case.caps.stop(PLUGIN, agent.id.clone()).expect("stopped");
    detached.assert_ends();
    assert!(!case.agent_homes().iter().any(|home| home.exists()));
}

/// Starts and stops a Full access agent whose harness detaches a process, which ends with it or its
/// stop says it cannot tell. A process another program detaches in the same moment makes it say so,
/// so the row asks again until one is confirmed. Input: how the harness is started, answering the
/// agent's id.
fn a_full_access_stop_ends_what_was_detached(start: fn(&Case) -> String) {
    let confirmed = (0..10).any(|_| {
        let (case, _) = super::policy::under(AgentPolicy {
            access: AgentAccess::Full,
            ..AgentPolicy::default()
        });
        let script = format!("#!/bin/sh\n{DETACH}\nwhile read -r line; do :; done\n");
        case.fake("claude", &script);
        let id = start(&case);
        let detached = Detached::written(&case.project.join(".crazyagent/worktrees").join(&id));
        let stopped = case.caps.stop(PLUGIN, id);
        assert!(stopped.is_err() || !detached.running());
        let unsure = Refusal::Failed {
            code: "agents_stop_unconfirmed".into(),
        };
        assert!([Ok(()), Err(unsure)].contains(&stopped), "{stopped:?}");
        stopped.is_ok()
    });
    assert!(confirmed, "no stop was confirmed");
}

#[test]
fn stopping_a_full_access_agent_ends_a_process_it_detached_or_says_it_cannot_tell() {
    a_full_access_stop_ends_what_was_detached(|case| case.start().expect("started").id);
}

#[test]
fn stopping_a_full_access_session_ends_a_process_it_detached_or_says_it_cannot_tell() {
    a_full_access_stop_ends_what_was_detached(|case| {
        let session = Action::Session {
            project: "p1".into(),
            harness: "claude-code".into(),
            rows: 24,
            cols: 80,
        };
        opened(case, session)
    });
}

#[test]
fn a_harness_that_exits_by_itself_ends_a_process_it_detached() {
    let (case, agent) = detaching("read -r go");
    let detached = Detached::written(&case.worktree(&agent));
    case.caps
        .send(PLUGIN, agent.id.clone(), "go".into())
        .expect("sent");
    detached.assert_ends();
}

#[test]
fn closing_a_project_shell_ends_a_process_it_detached() {
    let case = Case::new();
    let id = opened(
        &case,
        Action::Shell {
            project: "p1".into(),
            rows: 24,
            cols: 80,
        },
    );
    let script = case.project.join("detach.sh");
    fs::write(&script, format!("{DETACH}\n")).expect("the script");
    typed(&case, &id, "/bin/sh detach.sh\r");
    let detached = Detached::written(&case.project);
    case.caps.terminal(Action::Close { id }).expect("closed");
    detached.assert_ends();
}

#[test]
fn a_stop_not_confirmed_ended_is_reported_failed_and_keeps_the_run_files() {
    let mut case = Case::new();
    case.caps.runs = Arc::new(Runs::contained(unconfirming));
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    assert_eq!(
        case.caps.stop(PLUGIN, agent.id.clone()),
        Err(Refusal::Failed {
            code: "agents_stop_unconfirmed".into()
        })
    );
    assert!(case.agent_homes().iter().any(|home| home.exists()));
    let listed = case.caps.list(PLUGIN, "p1".into(), 0).expect("list");
    assert_eq!(listed.items[0].state, "stopped");
}

#[test]
fn a_host_that_leaves_takes_no_start_even_when_an_end_is_not_confirmed() {
    let mut case = Case::new();
    case.caps.runs = Arc::new(Runs::contained(unconfirming));
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    case.caps.leave().expect_err("unconfirmed");
    let refused = case.start().expect_err("the host is leaving");
    assert_eq!(
        refused,
        Refusal::Failed {
            code: "agents_host_stopping".into()
        }
    );
}

#[test]
fn a_host_stop_not_confirmed_ended_leaves_agents_startable() {
    let mut case = Case::new();
    case.caps.runs = Arc::new(Runs::contained(unconfirming));
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    case.caps.close(true).expect_err("unconfirmed");
    case.start()
        .expect("a later start is not refused as stopping");
}
