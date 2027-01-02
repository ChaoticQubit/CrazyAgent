use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

use kernel_processes::exec::Containment;
#[cfg(target_os = "macos")]
use kernel_sandbox::policy::{AgentAccess, AgentNetwork};
#[cfg(target_os = "macos")]
use sdk::Refusal;
#[cfg(target_os = "macos")]
use sdk::generated::agents::Provide;

#[cfg(target_os = "macos")]
use super::{Case, PLUGIN};
#[cfg(target_os = "macos")]
use crate::agents::TASK_BYTES_MAX;

struct Unconfirming;

impl Containment for Unconfirming {
    fn end(self: Box<Self>) -> Result<(), &'static str> {
        Err("still_running")
    }
}

/// Whether a command is the host's own git. Inputs: the command and whether its sandbox puts `--`
/// ahead of what it runs, as on Linux, where the folders it may read are words of their own.
fn is_own_git(command: &Command, divided: bool) -> bool {
    let is_git = |word: &OsStr| Path::new(word).file_name() == Some("git".as_ref());
    let mut ahead = command.get_program();
    is_git(ahead)
        || command.get_args().any(|word| {
            let run = !divided || ahead == "--";
            ahead = word;
            run && is_git(word)
        })
}

/// Starts a process whose end is not confirmed, unless it is the host's own git.
pub(super) fn unconfirming(
    command: &mut Command,
) -> std::io::Result<(std::process::Child, Option<Box<dyn Containment>>)> {
    let own = is_own_git(command, cfg!(target_os = "linux"));
    let child = kernel_processes::spawn_gate::spawn(command)?;
    if own {
        return Ok((child, None));
    }
    Ok((child, Some(Box::new(Unconfirming))))
}

#[test]
fn a_shell_that_may_read_a_folder_named_git_is_not_taken_for_the_hosts_own_git() {
    let linux = |runs: &[&str]| {
        let mut command = Command::new("/opt/helper");
        command.args(["--read", "/home/me/.cargo/git", "--"]);
        is_own_git(command.args(runs), true)
    };
    assert!(!linux(&["/bin/bash", "-l"]));
    assert!(linux(&["/usr/bin/git", "diff", "--", "a"]));
    assert!(is_own_git(&Command::new("git"), true));
    let mut macos = Command::new("/usr/bin/sandbox-exec");
    macos.args(["-p", "(version 1)", "/usr/bin/git", "diff", "--", "a"]);
    assert!(is_own_git(&macos, false));
}

/// Takes the project's network and its own branch away, which an agent and a terminal both had.
#[cfg(target_os = "macos")]
fn narrowed(saved: &std::sync::Mutex<kernel_sandbox::policy::AgentPolicy>) {
    let mut policy = saved.lock().expect("policy");
    policy.access = AgentAccess::Sandboxed;
    policy.network = AgentNetwork::None;
}

/// The project's activity rows that say an end is not known, newest first.
#[cfg(target_os = "macos")]
fn told(case: &Case) -> Vec<(String, String)> {
    let page = case.caps.activity(PLUGIN, "p1".into(), 0).expect("rows");
    let rows = page.items.into_iter();
    rows.filter(|row| row.kind == "end_unknown")
        .map(|row| (row.agent, row.text))
        .collect()
}

#[cfg(target_os = "macos")]
#[test]
fn a_lowered_access_tells_of_each_agent_and_terminal_whose_end_is_not_known() {
    let (mut case, saved) = super::raise::at(AgentAccess::OwnBranch);
    case.spawning(unconfirming);
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    let shell = super::raise::terminal(&case);
    case.caps.enforce_access();
    assert_eq!(told(&case), [], "nothing was lowered");
    narrowed(&saved);
    case.caps.enforce_access();
    let rows = told(&case);
    let [(of_shell, closed), (of_agent, stopped)] = rows.as_slice() else {
        panic!("{rows:?}");
    };
    assert_eq!((of_shell, of_agent), (&shell, &agent.id));
    let rest = "but it can't tell whether everything that was started there has ended, so a program may still be running. Restart this computer to end it for sure";
    assert_eq!(
        stopped,
        &format!(
            "The project's access was lowered, so CrazyAgent stopped Claude Code on \"fix the thing\", {rest}"
        )
    );
    assert_eq!(
        closed,
        &format!(
            "The project's access was lowered, so CrazyAgent closed a terminal of the project, {rest}"
        )
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_lowered_access_whose_stops_are_confirmed_tells_of_no_unknown_end() {
    let (case, saved) = super::raise::at(AgentAccess::OwnBranch);
    let agent = case.start().expect("started");
    case.printed(&agent, "ready");
    super::raise::terminal(&case);
    narrowed(&saved);
    case.caps.enforce_access();
    assert_eq!(told(&case), []);
    assert!(case.caps.held().shells.is_empty() && case.caps.held().live.is_empty());
}

#[cfg(target_os = "macos")]
static STARTED: std::sync::Mutex<Option<super::detached::Detached>> = std::sync::Mutex::new(None);

/// [`unconfirming`], and keeps the last process it started that is not the host's own git.
#[cfg(target_os = "macos")]
fn kept_unconfirming(
    command: &mut Command,
) -> std::io::Result<(std::process::Child, Option<Box<dyn Containment>>)> {
    let (child, containment) = unconfirming(command)?;
    if containment.is_some() {
        let pid = child.id().try_into().expect("a process number");
        *STARTED.lock().expect("the last start") = Some(super::detached::Detached::of(pid));
    }
    Ok((child, containment))
}

#[cfg(target_os = "macos")]
#[test]
fn a_start_that_fails_with_its_end_not_known_is_not_answered_as_a_stop() {
    let (mut case, _) = super::raise::at(AgentAccess::OwnBranch);
    case.spawning(kept_unconfirming);
    case.fake("claude", "#!/bin/sh\nexec /bin/sleep 600\n");
    let unread = "\u{1}".repeat(TASK_BYTES_MAX);
    let harness = "claude-code".into();
    let refused = case.caps.start(PLUGIN, "p1".into(), harness, unread);
    let code = "agents_start_unconfirmed".into();
    assert_eq!(refused.map(drop), Err(Refusal::Failed { code }));
    let started = STARTED.lock().expect("the last start").take();
    started.expect("the harness started").assert_ends();
}
