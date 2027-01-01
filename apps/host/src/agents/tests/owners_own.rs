use std::fs;

use kernel_processes::exec::Size;
use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use sdk::Refusal;
use sdk::generated::agents::Provide;

use super::detached::{DETACH, Detached};
use super::terminal::{opened, typed};
use super::{Case, PLUGIN};
use crate::agents::account_home::sign_in_home;
use crate::agents::terminal::{Action, Answer};

const SIZE: Size = Size { rows: 24, cols: 80 };

fn tab(case: &Case) -> String {
    opened(
        case,
        Action::Shell {
            project: "p1".into(),
            rows: SIZE.rows,
            cols: SIZE.cols,
        },
    )
}

fn in_the_editor(case: &Case) -> String {
    case.caps
        .editor_shell("p1", AgentAccess::Full, None, SIZE)
        .expect("an editor's shell")
}

/// Opens a shell of a project at Full access, has it detach a process, ends the shell with the
/// project's access at a level and checks that the process is left alone. Inputs: how the shell is
/// opened, the level and how it is ended.
fn leaves_alone(
    open: fn(&Case) -> String,
    level: AgentAccess,
    end: impl FnOnce(&Case, String) -> Result<(), Refusal>,
) {
    let (case, saved) = super::policy::under(AgentPolicy {
        access: AgentAccess::Full,
        ..AgentPolicy::default()
    });
    let id = open(&case);
    let script = case.project.join("detach.sh");
    fs::write(&script, format!("{DETACH}\n")).expect("the script");
    typed(&case, &id, "/bin/sh detach.sh\r");
    let detached = Detached::written(&case.project);
    saved.lock().expect("policy").access = level;
    assert_eq!(end(&case, id.clone()), Ok(()));
    let gone = case.caps.terminal(Action::Read { id, from: 0 });
    assert!(gone.is_err(), "the shell ended");
    assert!(detached.running(), "what the owner started was ended");
}

#[test]
fn closing_a_full_access_shell_leaves_what_it_detached_alone() {
    for open in [tab, in_the_editor] {
        leaves_alone(open, AgentAccess::Full, |case, id| {
            let closed = case.caps.terminal(Action::Close { id })?;
            assert_eq!(closed, Answer::Done);
            Ok(())
        });
    }
}

#[test]
fn a_host_that_stops_leaves_what_a_full_access_shell_detached_alone() {
    leaves_alone(tab, AgentAccess::Full, |case, _| case.caps.close(true));
    leaves_alone(tab, AgentAccess::Full, |case, _| case.caps.leave());
}

#[test]
fn a_lowered_access_leaves_what_a_full_access_shell_detached_alone() {
    leaves_alone(tab, AgentAccess::Sandboxed, |case, _| {
        case.caps.enforce_access();
        Ok(())
    });
}

#[test]
fn a_cancelled_sign_in_leaves_what_the_vendors_program_detached_alone() {
    let case = Case::new();
    let script = format!("#!/bin/sh\n{DETACH}\nread -r code\n");
    case.fake("claude", &script);
    let harness = || "claude-code".to_owned();
    case.caps
        .sign_in(PLUGIN, harness(), 3, false)
        .expect("started");
    let detached = Detached::written(&sign_in_home(&case.state_root(), "claude-code", 3));
    case.caps
        .sign_in_cancel(PLUGIN, harness(), 3)
        .expect("cancelled");
    assert!(
        detached.running(),
        "what the vendor's program left was ended"
    );
}
