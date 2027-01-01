use super::*;
use crate::net::SandboxNetwork;
use crate::test_hooks::STAND_IN;
use std::os::unix::fs::symlink;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// A project folder, empty, and the policy of an agent there. Output: the temp folder, the project
/// and the policy.
fn project() -> (tempfile::TempDir, PathBuf, ProjectSandbox) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let [project, home, tmp] = ["project", "home", "tmp"].map(|name| root.join(name));
    for folder in [&project, &home, &tmp] {
        fs::create_dir(folder).unwrap();
    }
    let network = SandboxNetwork::Only(Vec::new());
    let sandbox = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network).unwrap();
    (temp, project, sandbox)
}

fn held(sandbox: &ProjectSandbox) -> ShellHolds {
    let shell = sandbox.clone().for_project_shell();
    holds(&shell).unwrap().expect("a project shell")
}

fn named(folder: &Path, names: &[&str]) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = names.iter().map(|name| folder.join(name)).collect();
    paths.sort();
    paths
}

fn sorted(mut paths: Vec<PathBuf>) -> Vec<PathBuf> {
    paths.sort();
    paths
}

#[test]
fn a_project_shell_holds_the_names_the_macos_boundary_denies_and_no_other_policy_does() {
    let (_temp, project, sandbox) = project();
    for folder in [
        ".git/objects/info",
        ".crazyagent/worktrees/one",
        ".crazyagent/context",
        ".crazyagent/state",
    ] {
        fs::create_dir_all(project.join(folder)).unwrap();
    }
    for file in ["STAND-IN.md", "notes"] {
        fs::write(project.join(".crazyagent").join(file), "x\n").unwrap();
    }
    symlink("/tmp", project.join(".crazyagent/link")).unwrap();
    assert_eq!(holds(&sandbox).unwrap(), None);
    let held = held(&sandbox);
    let mut entries = named(
        &project,
        &[
            ".git",
            ".git/config",
            ".git/config.lock",
            ".git/index",
            ".git/index.lock",
            ".git/commondir",
            ".git/config.worktree",
            ".git/shallow",
            ".git/objects",
            ".git/objects/info",
            ".git/objects/info/alternates",
            ".git/objects/info/http-alternates",
        ],
    );
    entries.insert(0, project.clone());
    assert_eq!(sorted(held.entries), entries);
    let trees = [
        "context",
        ".git/hooks",
        ".git/rebase-merge",
        ".git/rebase-apply",
        ".git/remotes",
        ".git/branches",
        ".git/sequencer",
        ".git/modules",
        ".git/info",
        ".git/worktrees",
        ".git/objects/info/commit-graph",
        ".git/objects/info/commit-graphs",
        ".crazyagent",
        ".crazyagent/context",
        ".crazyagent/STAND-IN.md",
    ];
    assert_eq!(sorted(held.trees), named(&project, &trees));
    assert_eq!(held.stores, [project.join(".git")]);
    let begun = [".git/crazyagent-", ".git/sharedindex."];
    assert_eq!(sorted(held.begun), named(&project, &begun));
    assert_eq!(held.freed, [project.join(".git/crazyagent-kept-/kept")]);
    let openings = [
        ".crazyagent/notes",
        ".crazyagent/state",
        ".crazyagent/worktrees",
    ];
    assert_eq!(sorted(held.openings), named(&project, &openings));
    assert_eq!(sorted(held.fixed), named(&project, &openings[..2]));
    let copies = [".crazyagent/worktrees", "worktrees"];
    assert_eq!(sorted(held.fixed_in), named(&project, &copies));
}

/// A folder that is not there, or is a link or a file, is held whole, so nothing is made under its
/// name and none of the names in it goes free.
#[test]
fn a_folder_that_is_no_plain_one_is_held_whole() {
    let (temp, project, sandbox) = project();
    let whole = named(&project, &[".crazyagent", ".git", "context"]);
    assert_eq!(sorted(held(&sandbox).trees), whole);
    for name in [".git", ".crazyagent"] {
        symlink(temp.path(), project.join(name)).unwrap();
    }
    let linked = held(&sandbox);
    assert_eq!(sorted(linked.trees), whole);
    assert!(linked.openings.is_empty() && linked.begun.is_empty());
    fs::remove_file(project.join(".git")).unwrap();
    fs::create_dir(project.join(".git")).unwrap();
    let info = project.join(".git/objects/info");
    assert!(held(&sandbox).trees.contains(&project.join(".git/objects")));
    fs::create_dir(project.join(".git/objects")).unwrap();
    let held = held(&sandbox);
    assert!(held.trees.contains(&info) && !held.entries.contains(&info));
    assert!(held.entries.contains(&project.join(".git/objects")));
}

#[test]
fn a_state_folder_with_too_many_entries_starts_no_shell() {
    let (_temp, project, sandbox) = project();
    let state = project.join(".crazyagent");
    fs::create_dir(&state).unwrap();
    for number in 0..STATE_ENTRIES_MAX {
        fs::write(state.join(number.to_string()), "").unwrap();
    }
    assert_eq!(held(&sandbox).openings.len(), STATE_ENTRIES_MAX);
    fs::write(state.join("more"), "").unwrap();
    let refused = holds(&sandbox.for_project_shell()).unwrap_err();
    assert!(
        refused.to_string().contains("too many entries"),
        "{refused}"
    );
}

/// A kept path in a folder that is written whole has to be held, at the folder itself, far below it
/// and under a held one; one outside it does not.
#[test]
fn a_kept_path_in_a_written_folder_that_nothing_holds_stops_the_launch() {
    let written = [PathBuf::from("/p")];
    let held = |path: &Path| path.starts_with("/p/.git/hooks");
    let stops = |kept: &str| {
        let kept = [PathBuf::from(kept)];
        catch_unwind(|| kept_are_held(&written, kept.iter(), held)).is_err()
    };
    for (kept, stopped) in [
        ("/p/.git/hooks", false),
        ("/p/.git/hooks/pre-commit", false),
        ("/other/config", false),
        ("/p2", false),
        ("/p", true),
        ("/p/.git/config", true),
    ] {
        assert_eq!(stops(kept), stopped, "{kept}");
    }
}

#[test]
fn a_policy_for_an_agent_a_job_or_the_apps_git_is_never_a_project_shells() {
    let (_temp, _project, sandbox) = project();
    for other in [
        sandbox.clone().for_agent(),
        sandbox.clone().as_job_folder(),
        sandbox.clone().adding_worktrees(),
    ] {
        let marked = catch_unwind(AssertUnwindSafe(|| other.for_project_shell()));
        assert!(marked.is_err());
    }
    let shell = sandbox.for_project_shell();
    let later = shell.clone().adding_worktrees();
    assert!(catch_unwind(AssertUnwindSafe(|| holds(&later))).is_err());
    assert!(holds(&shell).is_ok());
}
