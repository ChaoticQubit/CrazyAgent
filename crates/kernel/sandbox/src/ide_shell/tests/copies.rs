use super::*;
use crate::copy_acts::Ground;
use crate::net::SandboxNetwork;
use crate::profile::ProjectSandbox;

/// An agent in a linked worktree or a clone of its own changes no git folder of another repository that
/// lies in it, and does besides each act the shared table gives it and no other.
#[test]
fn an_agent_in_its_copy_changes_no_git_folder_of_another_repository() {
    let mut found = Vec::new();
    for (kind, made) in [
        ("worktree", "git worktree add -q -b own \"$W\""),
        ("clone", "git clone -q . \"$W\""),
    ] {
        let scratch = tempfile::tempdir().unwrap();
        let base = scratch.path().canonicalize().unwrap();
        let ground = Ground::new(&base, ".stand-in-state/worktrees/own", made);
        let network = SandboxNetwork::Only(Vec::new());
        let sandbox = ProjectSandbox::new(
            &STAND_IN,
            &ground.project,
            &ground.home,
            &ground.tmp,
            network,
        );
        let sandbox = match kind {
            "worktree" => sandbox.unwrap().confine_to_worktree(&ground.copy),
            _ => sandbox.unwrap().confine_to_clone(&ground.copy),
        };
        let sandbox = sandbox.unwrap().allow_read(&ground.outside).unwrap();
        let profile = base.join("profile.sb");
        sandbox.install(&profile).unwrap();
        let surprises = ground.surprises(&|words| {
            let mut command = sandbox.command(&profile, Path::new("/bin/bash"));
            command.args(words).current_dir(&ground.copy);
            command
        });
        found.extend(surprises.iter().map(|line| format!("{kind}: {line}")));
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}
