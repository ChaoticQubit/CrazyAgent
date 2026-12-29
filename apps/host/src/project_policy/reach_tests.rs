use super::tests::{Folders, build, folders};
use super::{LaunchPaths, launch_policy};
use crate::layout::{LayoutScope, project_shell};
use kernel_sandbox::error::SandboxError;
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::policy::AgentPolicy;
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::shared_folders::{SharedAccess, SharedFolders, SharedScope};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

fn sandboxed(profile: &Path, program: &str, arguments: &[&Path]) -> bool {
    Command::new("/usr/bin/sandbox-exec")
        .arg("-f")
        .arg(profile)
        .arg(program)
        .args(arguments)
        .output()
        .unwrap()
        .status
        .success()
}

fn reads(installed: &InstalledSandbox, path: &Path) -> bool {
    sandboxed(installed.profile(), "/bin/cat", &[path])
}

fn writes(installed: &InstalledSandbox, path: &Path) -> bool {
    sandboxed(installed.profile(), "/usr/bin/touch", &[path])
}

fn git(project: &Path, args: &[&str]) {
    let done = Command::new("git")
        .args(["-c", "user.name=row", "-c", "user.email=row@localhost"])
        .args(args)
        .current_dir(project)
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

const LOCAL: [&str; 4] = ["data/x", "models/x", "src/cache/x", "loose"];

fn prepared() -> Folders {
    let folders = folders();
    let project = &folders.project;
    for folder in ["data", "models", "src/cache"] {
        fs::create_dir_all(project.join(folder)).unwrap();
    }
    fs::write(project.join(".gitignore"), "data/\nmodels/\ncache/\n").unwrap();
    fs::write(project.join("src/main"), "value").unwrap();
    for file in LOCAL {
        fs::write(project.join(file), "value").unwrap();
    }
    fs::write(project.join(".env"), "value").unwrap();
    git(project, &["add", ".gitignore", "src/main"]);
    git(project, &["commit", "-q", "-m", "source"]);
    folders
}

fn choice(scope: SharedScope, access: SharedAccess, chosen: &[&str]) -> LaunchPaths {
    LaunchPaths::under(AgentPolicy {
        shared_folders: SharedFolders {
            scope,
            access,
            chosen: chosen.iter().map(|name| (*name).to_owned()).collect(),
            secrets: Vec::new(),
        },
        ..AgentPolicy::default()
    })
}

fn readable(installed: &InstalledSandbox, project: &Path) -> Vec<&'static str> {
    LOCAL
        .into_iter()
        .chain(["late/x", "src/main", ".env"])
        .filter(|file| reads(installed, &project.join(file)))
        .collect()
}

fn late(project: &Path) {
    fs::create_dir(project.join("late")).unwrap();
    fs::write(project.join("late/x"), "value").unwrap();
}

fn refused(folders: &Folders, paths: &LaunchPaths) -> String {
    match build(folders, paths) {
        Err(SandboxError::Invalid(code)) => code,
        other => panic!("{:?}", other.map(drop)),
    }
}

#[test]
fn each_choice_gives_an_agent_exactly_the_folders_it_names() {
    let rows: [(SharedScope, &[&str]); 3] = [
        (
            SharedScope::All,
            &[
                "data/x",
                "models/x",
                "src/cache/x",
                "loose",
                "late/x",
                "src/main",
            ],
        ),
        (SharedScope::Chosen, &["data/x", "src/main"]),
        (SharedScope::None, &["src/main"]),
    ];
    for (scope, open) in rows {
        let folders = prepared();
        let project = folders.project.clone();
        let paths = choice(scope, SharedAccess::ReadOnly, &["data"]);
        let installed = build(&folders, &paths).unwrap();
        late(&project);

        assert_eq!(readable(&installed, &project), open, "{scope:?}");
        assert!(!writes(&installed, &project.join("data/x")), "{scope:?}");
        let own = project.join(".crazyagent/worktrees/w/own");
        assert!(writes(&installed, &own), "{scope:?}");
    }
}

#[test]
fn read_write_opens_only_the_shared_untracked_folders_to_writes() {
    for (scope, open) in [
        (SharedScope::All, [true, true]),
        (SharedScope::Chosen, [true, false]),
        (SharedScope::None, [false, false]),
    ] {
        let folders = prepared();
        let project = folders.project.clone();
        let paths = choice(scope, SharedAccess::ReadWrite, &["data"]);
        let installed = build(&folders, &paths).unwrap();

        for (file, expected) in ["data/x", "models/x"].into_iter().zip(open) {
            assert_eq!(
                writes(&installed, &project.join(file)),
                expected,
                "{scope:?}"
            );
        }
        assert!(!writes(&installed, &project.join("src/main")), "{scope:?}");
    }
}

#[test]
fn a_link_inside_a_shared_folder_opens_nothing_more() {
    let folders = prepared();
    let project = folders.project.clone();
    let outside = project.parent().unwrap().join("outside");
    fs::write(&outside, "value").unwrap();
    symlink(&outside, project.join("data/out")).unwrap();
    symlink(project.join("models/x"), project.join("data/sibling")).unwrap();
    let paths = choice(SharedScope::Chosen, SharedAccess::ReadOnly, &["data"]);
    let installed = build(&folders, &paths).unwrap();

    assert!(!reads(&installed, &project.join("data/out")));
    assert!(!reads(&installed, &project.join("data/sibling")));
}

#[test]
fn a_chosen_folder_that_is_gone_or_a_link_refuses_the_launch() {
    let folders = prepared();
    symlink(
        folders.project.join("models"),
        folders.project.join("alias"),
    )
    .unwrap();
    for (name, code) in [
        ("gone", "shared_folders_missing"),
        ("Data", "shared_folders_missing"),
        ("loose", "shared_folders_missing"),
        ("alias", "shared_folders_link"),
    ] {
        let paths = choice(SharedScope::Chosen, SharedAccess::ReadOnly, &[name]);
        assert_eq!(refused(&folders, &paths), code, "{name}");
    }
}

#[test]
fn a_listing_git_cannot_give_refuses_a_narrowed_choice() {
    let folders = prepared();
    fs::write(folders.project.join(".git/index"), "broken").unwrap();
    let paths = choice(SharedScope::None, SharedAccess::ReadOnly, &[]);

    assert_eq!(refused(&folders, &paths), "shared_folders_unlisted");
}

#[test]
fn a_saved_choice_nobody_knows_starts_nothing() {
    for saved in [
        r#"{"access":"sandboxed","toolchains":[],"shared_folders":{"scope":"most"}}"#,
        r#"{"access":"sandboxed","toolchains":[],"shared_folders":{"access":"write"}}"#,
        r#"{"access":"sandboxed","toolchains":[],"shared_folders":null}"#,
    ] {
        assert!(launch_policy(Some(saved)).is_err(), "{saved}");
    }
}

#[test]
fn a_saved_choice_that_lost_its_scope_shares_no_folder() {
    let scope = |shared: &str| {
        let saved = format!(r#"{{"access":"sandboxed","toolchains":[]{shared}}}"#);
        let policy = launch_policy(Some(&saved)).unwrap();
        policy.shared_folders.scope
    };

    assert_eq!(scope(""), SharedScope::All);
    assert_eq!(
        scope(r#","shared_folders":{"scope":"all"}"#),
        SharedScope::All
    );
    for lost in [r#"{}"#, r#"{"chosen":["data"]}"#] {
        let shared = format!(r#","shared_folders":{lost}"#);
        assert_eq!(scope(&shared), SharedScope::None, "{lost}");
    }
}

fn shell_reads(folders: &Folders, paths: &LaunchPaths) -> Vec<&'static str> {
    let _scope = LayoutScope::enter(&folders.layout);
    let command = project_shell(
        &folders.layout,
        "project",
        &folders.project,
        Path::new("/bin/zsh"),
        paths,
        SandboxNetwork::Open,
    )
    .unwrap();
    let profile = Path::new(command.get_args().nth(1).unwrap());
    LOCAL
        .into_iter()
        .chain(["src/main", ".env"])
        .filter(|file| sandboxed(profile, "/bin/cat", &[&folders.project.join(file)]))
        .collect()
}

#[test]
fn a_project_shell_keeps_out_what_the_choice_does_not_share() {
    let folders = prepared();
    let under = |scope| shell_reads(&folders, &choice(scope, SharedAccess::ReadOnly, &["data"]));

    assert_eq!(
        under(SharedScope::All),
        [
            "data/x",
            "models/x",
            "src/cache/x",
            "loose",
            "src/main",
            ".env"
        ]
    );
    assert_eq!(under(SharedScope::Chosen), ["data/x", "src/main"]);
    assert_eq!(under(SharedScope::None), ["src/main"]);
}
