use crate::copy_acts::Ground;
use crate::error::SandboxError;
use crate::linux::launch::*;
use crate::net::SandboxNetwork;
use crate::profile::ProjectSandbox;
use crate::settings::LinuxSupervisor;
use crate::test_hooks::STAND_IN;

/// Tries the shared table in both launches of an agent in a copy: as this computer starts it and under
/// the Landlock helper alone. A policy the product refuses is assembled on the backend this computer
/// picks for the same agent unconfined. Inputs: the script that makes the copy, how a policy is
/// confined to it and the reason the product refuses that policy, if it does.
fn holds(
    made: &str,
    confined: impl Fn(ProjectSandbox, &Path) -> ProjectSandbox,
    refusal: Option<&str>,
) {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path().canonicalize().unwrap();
    let ground = Ground::new(&base, ".stand-in-state/worktrees/own", made);
    let data = base.join("data");
    std::fs::create_dir(&data).unwrap();
    let helper = helper_beside_engine().unwrap();
    for alone in [false, true] {
        let network = SandboxNetwork::Only(Vec::new());
        let [project, home, tmp] = [&ground.project, &ground.home, &ground.tmp];
        let unconfined = || {
            let network = network.clone();
            ProjectSandbox::new(&STAND_IN, project, home, tmp, network).unwrap()
        };
        let readable = |sandbox: ProjectSandbox| sandbox.allow_read(&ground.outside).unwrap();
        let detect = |sandbox| match alone {
            true => LinuxSandbox::detect_among(sandbox, &helper, &[]),
            false => LinuxSandbox::detect(sandbox, &helper),
        };
        let sandbox = readable(confined(unconfined(), &ground.copy));
        let launch = match refusal {
            None => detect(sandbox).unwrap(),
            Some(refusal) => {
                let backend = detect(readable(unconfined())).unwrap().backend().clone();
                let refused = detect(readable(confined(unconfined(), &ground.copy)));
                assert!(
                    matches!(&refused, Err(SandboxError::Unavailable(reason)) if reason == refusal),
                    "{:?}",
                    refused.err()
                );
                LinuxSandbox::assembled(sandbox, backend, None, None)
            }
        };
        let launch = launch.supervise(LinuxSupervisor::On, Some(&data));
        assert!(launch.supervision().is_some(), "no call supervisor here");
        let surprises = ground.surprises(&|words| {
            let mut harness = Command::new("/bin/bash");
            harness.args(words).current_dir(&ground.copy);
            let mut command = launch.wrap(&harness).unwrap();
            command.env_remove(RUN_GROUP);
            command
        });
        assert!(
            surprises.is_empty(),
            "{:?}:\n{}",
            launch.backend(),
            surprises.join("\n")
        );
    }
}

/// An agent in a linked worktree of its own changes no git folder of another repository that lies in
/// it, as on macOS.
#[test]
fn an_agent_in_a_linked_worktree_changes_no_git_folder_of_another_repository() {
    let made = "git worktree add -q -b own \"$W\"";
    let confined =
        |sandbox: ProjectSandbox, copy: &Path| sandbox.confine_to_worktree(copy).unwrap();
    holds(made, confined, None);
}

/// The product refuses an agent in a clone of its own on Linux, and the launch assembled past that
/// refusal changes no git folder of another repository that lies in the clone.
#[test]
fn an_agent_in_a_clone_of_its_own_changes_no_git_folder_of_another_repository() {
    let made = "git clone -q . \"$W\"";
    let confined = |sandbox: ProjectSandbox, copy: &Path| sandbox.confine_to_clone(copy).unwrap();
    holds(made, confined, Some(CLONE_UNAVAILABLE));
}

/// The guard of every `.git` that is not the launch's own goes to a launch that stands in a copy or in
/// a project shell, and to none that adds worktrees, which the app's own git does.
#[test]
fn the_git_guard_is_whole_for_an_agent_in_its_copy_and_never_for_the_apps_git() {
    let site = super::own_git_rows::Site::new();
    let copy = site.copy();
    let agent = || site.agent().confine_to_worktree(&copy).unwrap();
    assert!(git_own(&agent()).whole);
    assert!(git_own(&site.agent().for_project_shell()).whole);
    for other in [
        site.agent(),
        site.agent().adding_worktrees(),
        agent().adding_worktrees(),
    ] {
        assert!(!git_own(&other).whole);
    }
}
