use super::LaunchPaths;
use super::tests::{Folders, build, folders};
use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::shared_folders::{SharedFolders, SharedScope};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

fn ran(installed: &InstalledSandbox, program: &str, arguments: &[&Path]) -> bool {
    Command::new("/usr/bin/sandbox-exec")
        .arg("-f")
        .arg(installed.profile())
        .arg(program)
        .args(arguments)
        .output()
        .unwrap()
        .status
        .success()
}

fn reads(installed: &InstalledSandbox, path: &Path) -> bool {
    ran(installed, "/bin/cat", &[path])
}

fn secrets(folder: &Path) {
    for name in [".env", "server.key", ".env.example", "plain"] {
        fs::write(folder.join(name), "value").unwrap();
    }
}

fn prepared() -> Folders {
    let folders = folders();
    secrets(&folders.project);
    secrets(&folders.project.join(".crazyagent/worktrees/w"));
    folders
}

#[test]
fn an_agent_cannot_read_the_project_secrets_and_reads_its_own_copy() {
    let folders = prepared();
    let project = &folders.project;
    let own = project.join(".crazyagent/worktrees/w");
    symlink(project.join(".env"), project.join("alias")).unwrap();
    symlink(project.join("server.key"), own.join("alias")).unwrap();
    let installed = build(&folders, &LaunchPaths::default()).unwrap();
    fs::write(project.join("Late.PEM"), "value").unwrap();
    fs::create_dir(project.join("deep")).unwrap();
    fs::write(project.join("deep/.Env.Local"), "value").unwrap();

    assert!(reads(&installed, &project.join("plain")));
    assert!(reads(&installed, &project.join(".env.example")));
    for closed in [".env", "server.key", "Late.PEM", "deep/.Env.Local", "alias"] {
        assert!(!reads(&installed, &project.join(closed)), "{closed}");
    }
    assert!(!reads(&installed, &own.join("alias")));
    assert!(!ran(
        &installed,
        "/bin/ln",
        &[&project.join(".env"), &own.join("hard")],
    ));
    for copied in [".env", "server.key"] {
        assert!(reads(&installed, &own.join(copied)), "{copied}");
    }
}

#[test]
fn a_shared_back_secret_opens_only_under_a_choice_that_shares_it() {
    let folders = prepared();
    let chosen = |scope| {
        let policy = AgentPolicy {
            shared_folders: SharedFolders {
                scope,
                secrets: vec![".env".to_owned()],
                ..SharedFolders::default()
            },
            ..AgentPolicy::default()
        };
        build(&folders, &LaunchPaths::under(policy)).unwrap()
    };

    let all = chosen(SharedScope::All);
    assert!(reads(&all, &folders.project.join(".env")));
    assert!(!reads(&all, &folders.project.join("server.key")));
    drop(all);

    let none = chosen(SharedScope::None);
    assert!(!reads(&none, &folders.project.join(".env")));
}

#[test]
fn full_access_keeps_no_secret_closed() {
    let folders = prepared();
    let policy = AgentPolicy {
        access: AgentAccess::Full,
        ..AgentPolicy::default()
    };

    let installed = build(&folders, &LaunchPaths::under(policy)).unwrap();

    assert!(installed.is_unconfined());
    assert_eq!(installed.sandbox().project_secrets(), None);
}
