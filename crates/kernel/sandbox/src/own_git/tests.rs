use super::*;
use crate::net::SandboxNetwork;
use crate::profile::consts::{GIT_STATE_FILES, GIT_STATE_TREES};
use crate::settings::LinuxSockets;
use crate::test_hooks::STAND_IN;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// A project with a git folder as git lays it out and one worktree's git folder in it, and a
/// policy over it. Output: the temp folder, the project's git folder and the policy.
fn repository() -> (tempfile::TempDir, PathBuf, ProjectSandbox) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let [project, home, tmp] = ["project", "home", "tmp"].map(|name| root.join(name));
    let git = project.join(".git");
    for folder in [
        &home,
        &tmp,
        &git.join("objects/info"),
        &git.join("objects/pack"),
        &git.join("refs/heads"),
        &git.join("worktrees/ag-1"),
    ] {
        fs::create_dir_all(folder).unwrap();
    }
    let network = SandboxNetwork::Only(Vec::new());
    let sandbox = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network).unwrap();
    (temp, git, sandbox)
}

fn below(git: &Path, names: &[&str]) -> BTreeSet<PathBuf> {
    names.iter().map(|name| git.join(name)).collect()
}

/// Whether a path is held: a held name itself, or anything at or below a held tree.
fn held(own: &OwnGit, path: &Path) -> bool {
    own.entries.iter().any(|entry| entry == path)
        || own.trees.iter().any(|tree| path.starts_with(tree))
}

#[test]
fn the_apps_git_writes_the_git_folder_less_exactly_the_names_that_are_held() {
    let (_temp, git, sandbox) = repository();
    let own = opened(&sandbox.adding_worktrees())
        .unwrap()
        .expect("one grant");
    assert_eq!(own.folder, git);
    let entries = [
        "config",
        "config.lock",
        "index",
        "index.lock",
        "commondir",
        "config.worktree",
        "shallow",
        "worktrees/ag-1/commondir",
        "worktrees/ag-1/gitdir",
        "worktrees/ag-1/config.worktree",
        "objects/pack/multi-pack-index",
    ];
    let trees = [
        "hooks",
        "rebase-merge",
        "rebase-apply",
        "remotes",
        "branches",
        "sequencer",
        "modules",
        "info",
        "objects/info",
        "worktrees/ag-1/modules",
        "worktrees/ag-1/rebase-merge",
        "worktrees/ag-1/rebase-apply",
        "worktrees/ag-1/sequencer",
        "objects/pack/multi-pack-index.d",
    ];
    assert_eq!(own.entries.len(), entries.len());
    assert_eq!(own.trees.len(), trees.len());
    assert_eq!(
        own.entries.iter().cloned().collect::<BTreeSet<_>>(),
        below(&git, &entries)
    );
    assert_eq!(
        own.trees.iter().cloned().collect::<BTreeSet<_>>(),
        below(&git, &trees)
    );
}

/// The `.git` of a copy that is there is held, a link file or a folder, and one of a copy to come
/// is not. A link in place of the copies' folder, or of a copy, holds nothing behind it.
#[test]
fn the_git_link_of_each_copy_that_is_there_is_held() {
    let (temp, git, sandbox) = repository();
    let sandbox = sandbox.adding_worktrees();
    let links = || opened(&sandbox).unwrap().expect("one grant").links;
    assert_eq!(links(), Vec::<PathBuf>::new());
    let copies = git.with_file_name(".crazyagent").join("worktrees");
    fs::create_dir_all(copies.join("ag-1")).unwrap();
    fs::create_dir_all(copies.join("ag-2/.git")).unwrap();
    fs::create_dir_all(copies.join("empty")).unwrap();
    fs::write(copies.join("ag-1/.git"), "gitdir: x\n").unwrap();
    fs::write(copies.join("note"), "x\n").unwrap();
    let outside = temp.path().join("outside");
    fs::create_dir_all(outside.join("ag-3/.git")).unwrap();
    std::os::unix::fs::symlink(outside.join("ag-3"), copies.join("linked")).unwrap();
    let mut found = links();
    found.sort();
    assert_eq!(found, [copies.join("ag-1/.git"), copies.join("ag-2/.git")]);
    fs::rename(&copies, copies.with_file_name("aside")).unwrap();
    std::os::unix::fs::symlink(&outside, &copies).unwrap();
    assert_eq!(links(), Vec::<PathBuf>::new());
}

#[test]
fn every_path_a_git_command_of_the_app_makes_is_open() {
    let (_temp, git, sandbox) = repository();
    let own = opened(&sandbox.adding_worktrees())
        .unwrap()
        .expect("one grant");
    for name in [
        "worktrees/ag-2",
        "worktrees/ag-2/gitdir",
        "worktrees/ag-2/commondir",
        "worktrees/ag-1/index.lock",
        "worktrees/ag-1/HEAD",
        "packed-refs.lock",
        "HEAD.lock",
        "refs/heads/agent/ag-2",
        "refs/landing/pending/0",
        "logs/HEAD",
        "objects/ab/cdef",
        "objects/pack/tmp_pack_1",
    ] {
        assert!(!held(&own, &git.join(name)), "{name}");
    }
}

/// No policy an agent starts with gets the grant: the project's, one confined to a worktree
/// and one confined to a clone.
#[test]
fn an_agent_policy_is_given_no_git_folder_grant() {
    let (temp, git, sandbox) = repository();
    assert_eq!(opened(&sandbox).unwrap(), None);
    let open = sandbox.clone().limit_sockets(LinuxSockets::TcpPorts);
    assert_eq!(opened(&open).unwrap(), None);
    let lease = temp.path().canonicalize().unwrap().join("lease");
    fs::create_dir(&lease).unwrap();
    assert_eq!(
        opened(&sandbox.allow_worktree(&lease).unwrap()).unwrap(),
        None
    );
    assert!(git.is_dir());
}

#[test]
fn a_project_with_no_plain_git_folder_gets_no_grant() {
    let (_temp, git, sandbox) = repository();
    let sandbox = sandbox.adding_worktrees();
    let aside = git.with_file_name("aside");
    fs::rename(&git, &aside).unwrap();
    assert_eq!(opened(&sandbox).unwrap(), None);
    std::os::unix::fs::symlink(&aside, &git).unwrap();
    assert_eq!(opened(&sandbox).unwrap(), None);
}

/// A folder git follows that is absent or a link is held by its own name, so nothing is held in
/// a folder that is not there and nothing is written through the link.
#[test]
fn a_missing_or_linked_folder_of_the_git_folder_is_held_whole() {
    let (temp, git, sandbox) = repository();
    let sandbox = sandbox.adding_worktrees();
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, git.join("worktrees/linked")).unwrap();
    fs::remove_dir_all(git.join("objects")).unwrap();
    let own = opened(&sandbox).unwrap().expect("one grant");
    assert!(held(&own, &git.join("worktrees/linked/gitdir")));
    assert!(held(&own, &git.join("objects/ab/cdef")));
    assert!(!own.trees.contains(&git.join("objects/info")));
    assert!(
        !own.trees
            .iter()
            .chain(&own.entries)
            .any(|path| path.starts_with(git.join("objects/pack")))
    );
    fs::remove_dir_all(git.join("worktrees")).unwrap();
    std::os::unix::fs::symlink(&outside, git.join("worktrees")).unwrap();
    let own = opened(&sandbox).unwrap().expect("one grant");
    assert!(held(&own, &git.join("worktrees/ag-2")));
    fs::remove_file(git.join("worktrees")).unwrap();
    let own = opened(&sandbox).unwrap().expect("one grant");
    assert!(!held(&own, &git.join("worktrees/ag-2")));
}

/// The second file of an index git keeps in two is held as the index is. The one of a worktree's own
/// index stays open, as that index does.
#[test]
fn the_second_file_of_the_projects_index_is_held() {
    let (_temp, git, sandbox) = repository();
    let shared = "sharedindex.0123456789abcdef0123456789abcdef01234567";
    let other = git.join("worktrees/ag-1").join(shared);
    fs::write(git.join(shared), "").unwrap();
    fs::write(&other, "").unwrap();
    let own = opened(&sandbox.adding_worktrees())
        .unwrap()
        .expect("one grant");
    assert!(held(&own, &git.join(shared)));
    assert!(!held(&own, &other));
}

/// What the macOS profile keeps from every process in the project's git folder is held here too.
#[test]
fn every_protected_path_of_the_git_folder_is_held() {
    let (_temp, git, sandbox) = repository();
    let sandbox = sandbox.adding_worktrees();
    let own = opened(&sandbox).unwrap().expect("one grant");
    let protected = sandbox.protected_paths();
    let inside: Vec<&PathBuf> = protected
        .iter()
        .filter(|path| path.starts_with(&git))
        .collect();
    assert_eq!(inside.len(), 4, "{inside:?}");
    let state = GIT_STATE_TREES.iter().chain(&GIT_STATE_FILES);
    for path in state
        .map(|name| git.join(name))
        .chain(inside.into_iter().cloned())
    {
        assert!(held(&own, &path), "{}", path.display());
    }
}

/// The setting that starts no agent with a limited network leaves the app's git, which has no
/// network at all, and refuses it any port.
#[test]
fn the_apps_git_with_no_network_runs_under_every_sockets_setting() {
    use crate::net::SandboxRemote;
    use crate::profile::consts::LINUX_LIMITED_NETWORK_OFF;
    let (temp, _git, sandbox) = repository();
    let program = Path::new("/bin/sh");
    let refused = |sandbox: ProjectSandbox| {
        let sandbox = sandbox.limit_sockets(LinuxSockets::Refuse);
        sandbox.linux_refusal(program)
    };
    assert_eq!(refused(sandbox.clone().adding_worktrees()), None);
    assert_eq!(refused(sandbox.clone()), Some(LINUX_LIMITED_NETWORK_OFF));
    let root = temp.path().canonicalize().unwrap();
    let reaching = ProjectSandbox::new(
        &STAND_IN,
        sandbox.project_root(),
        &root.join("home"),
        &root.join("tmp"),
        SandboxNetwork::Only(vec![SandboxRemote::Loopback(8080)]),
    )
    .unwrap();
    assert_eq!(
        refused(reaching.adding_worktrees()),
        Some(LINUX_LIMITED_NETWORK_OFF)
    );
}
