use super::terminal::{opened, typed};
use super::*;
use crate::agents::terminal::Action;
use kernel_processes::exec::{Containment, Runs};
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
        let unique = crazyagent_macos_fs::process_ids(pid)
            .expect("the detached process is running")
            .unique;
        Self { pid, unique }
    }

    fn running(&self) -> bool {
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

struct Unconfirming;

impl Containment for Unconfirming {
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        Err("still_running")
    }
}

/// Starts a process whose end is not confirmed, unless it is the host's own git.
pub(super) fn unconfirming(
    command: &mut Command,
) -> std::io::Result<(std::process::Child, Option<Box<dyn Containment>>)> {
    let is_git = |word: &std::ffi::OsStr| Path::new(word).file_name() == Some("git".as_ref());
    let own = is_git(command.get_program()) || command.get_args().any(is_git);
    let child = kernel_processes::spawn_gate::spawn(command)?;
    if own {
        return Ok((child, None));
    }
    Ok((child, Some(Box::new(Unconfirming))))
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
