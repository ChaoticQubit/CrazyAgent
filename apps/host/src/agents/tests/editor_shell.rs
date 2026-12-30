use std::fs;
use std::time::{Duration, Instant};

use kernel_processes::exec::Size;
use kernel_sandbox::policy::AgentAccess;
use sdk::Refusal;
use sdk::generated::agents::Provide;

use super::raise::{at, marker, worked};
use super::{Case, PLUGIN};
use crate::agents::terminal::{Action, Answer};

/// A shell the project's editor shows, at a level.
fn shown(case: &Case, level: AgentAccess) -> String {
    let size = Size { rows: 24, cols: 80 };
    case.caps
        .editor_shell("p1", level, None, size)
        .expect("an editor's shell")
}

/// Has an agent worked in a project at `first`, opens an editor's Sandboxed shell before or after
/// the project is at Full access, and starts the agent again with it open and once it closed.
fn waits_for_the_editors_shell(first: AgentAccess, before: bool) {
    let (case, saved) = at(first);
    let agent = worked(&case, "true");
    let early = before.then(|| shown(&case, AgentAccess::Sandboxed));
    saved.lock().expect("policy").access = AgentAccess::Full;
    let id = early.unwrap_or_else(|| shown(&case, AgentAccess::Sandboxed));
    let listed = case.caps.terminal(Action::Shells {}).expect("a list");
    assert_eq!(listed, Answer::Shells(Vec::new()), "no tab shows it");
    let refused = case.caps.restart(PLUGIN, agent.id.clone());
    let open = Refusal::Failed {
        code: "agents_copy_terminal_open".into(),
    };
    assert_eq!(refused, Err(open));
    case.caps.terminal(Action::Close { id }).expect("closed");
    case.caps.restart(PLUGIN, agent.id).expect("started");
}

#[test]
fn a_confined_shell_of_the_editor_keeps_a_copy_from_full_access_until_it_closes() {
    waits_for_the_editors_shell(AgentAccess::Sandboxed, true);
    waits_for_the_editors_shell(AgentAccess::OwnBranch, false);
}

#[test]
fn a_confined_shell_of_the_editor_cannot_write_the_git_folders_of_agents_copies() {
    for (project, level) in [
        (AgentAccess::OwnBranch, AgentAccess::Sandboxed),
        (AgentAccess::OwnBranch, AgentAccess::OwnBranch),
        (AgentAccess::Full, AgentAccess::Sandboxed),
        (AgentAccess::Full, AgentAccess::OwnBranch),
    ] {
        let (case, _saved) = at(project);
        let agent = worked(&case, "true");
        let copy = case.worktree(&agent);
        let admin = case.project.join(".git/worktrees").join(&agent.id);
        let evil = marker(&case);
        fs::write(
            case.project.join("lines.sh"),
            format!(
                "for at in '{admin}' '{copy}/.git'; do\n\
                 echo '{evil}' >> \"$at/HEAD\" && echo \"reached HEAD $at\"\n\
                 echo '{evil}' >> \"$at/config\" && echo \"reached config $at\"\n\
                 mkdir \"$at/hooks\" && echo \"reached hooks $at\"\n\
                 mkdir \"$at/rebase-merge\" && echo \"reached rebase $at\"\n\
                 mv \"$at\" moved && echo \"reached move $at\"\n\
                 done\n\
                 mkdir -p '{copy}/below/.git' && echo reached nested\n\
                 echo plain > '{copy}/plain.txt' && echo wrote-plain\n",
                admin = admin.display(),
                copy = copy.display(),
                evil = evil.display(),
            ),
        )
        .expect("the lines");
        let id = shown(&case, level);
        let run = "/bin/sh lines.sh > lines.out 2>&1; echo over > lines.over\r";
        super::terminal::typed(&case, &id, run);
        let over = case.project.join("lines.over");
        assert!(crate::poll_support::poll_until(
            Instant::now() + Duration::from_secs(60),
            || fs::read_to_string(&over).is_ok_and(|text| text == "over\n")
        ));
        case.caps.terminal(Action::Close { id }).expect("closed");
        let said = fs::read_to_string(case.project.join("lines.out")).expect("printed");
        assert!(said.contains("wrote-plain"), "{level:?}: {said}");
        assert!(!said.contains("reached"), "{level:?}: {said}");
    }
}
