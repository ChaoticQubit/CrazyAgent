use super::*;
use crate::copy_acts::{CLONE, Ground};
use crate::error::SandboxError;
use crate::net::SandboxNetwork;
use crate::profile::ProjectSandbox;

/// Tries the shared table under the boundary of an agent in its copy. Inputs: the script that makes the
/// copy and how a policy is confined to it.
fn holds(
    made: &str,
    confined: impl Fn(ProjectSandbox, &Path) -> Result<ProjectSandbox, SandboxError>,
) {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path().canonicalize().unwrap();
    let ground = Ground::new(&base, ".stand-in-state/worktrees/own", made);
    let network = SandboxNetwork::Only(Vec::new());
    let [project, home, tmp] = [&ground.project, &ground.home, &ground.tmp];
    let sandbox = ProjectSandbox::new(&STAND_IN, project, home, tmp, network).unwrap();
    let sandbox = confined(sandbox, &ground.copy).unwrap();
    let sandbox = sandbox.allow_read(&ground.outside).unwrap();
    let profile = base.join("profile.sb");
    sandbox.install(&profile).unwrap();
    let surprises = ground.surprises(&|words| {
        let mut command = sandbox.command(&profile, Path::new("/bin/bash"));
        command.args(words).current_dir(&ground.copy);
        command
    });
    assert!(surprises.is_empty(), "{}", surprises.join("\n"));
}

/// An agent in a linked worktree of its own changes no git folder of another repository that lies in
/// it, and does besides each act the shared table gives it and no other.
#[test]
fn an_agent_in_a_linked_worktree_changes_no_git_folder_of_another_repository() {
    let made = "git worktree add -q -b own \"$W\"";
    holds(made, |sandbox, copy| sandbox.confine_to_worktree(copy));
}

/// An agent in a clone of its own changes no git folder of another repository that lies in it, and does
/// besides each act the shared table gives it and no other.
#[test]
fn an_agent_in_a_clone_of_its_own_changes_no_git_folder_of_another_repository() {
    holds(CLONE, |sandbox, copy| sandbox.confine_to_clone(copy));
}
