//! Where the git that signs in for the owner finds the programs it starts.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use kernel_processes::finding::Places;

use super::super::editor::mirror::looked_in;
use crate::layout::{HostLayout, LayoutScope, host_finding_seed};

/// Puts a stand-in for ssh in a folder, which is made.
fn planted(folder: &Path) -> PathBuf {
    fs::create_dir_all(folder).unwrap();
    let ssh = folder.join("ssh");
    fs::write(&ssh, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    ssh
}

#[test]
fn no_folder_a_confined_program_writes_is_looked_in_for_a_program() {
    let built = std::env::current_exe().unwrap();
    let away = tempfile::tempdir_in(built.parent().unwrap()).unwrap();
    let root = away.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let layout = HostLayout::from_env(|name| match name {
        "HOME" => Some(OsString::from(&home)),
        _ => None,
    })
    .unwrap();
    layout.prepare().unwrap();
    let _scope = LayoutScope::enter(&layout);
    let (project, other) = (root.join("project"), root.join("other"));
    let temp = tempfile::tempdir().unwrap();
    let short = tempfile::Builder::new()
        .prefix("ca-pl-")
        .tempdir_in("/tmp")
        .unwrap();
    let kept = home.join("tools/bin");
    planted(&kept);
    fs::create_dir_all(other.join(".crazyagent")).unwrap();
    let state = layout.state_root();
    let mut open = vec![
        project.join("bin"),
        project.join(".crazyagent/worktrees/a/bin"),
        other.join("bin"),
        other.join(".crazyagent/worktrees/a/bin"),
        layout.agents().join("r1/home/.local/bin"),
        layout.agents().join("r1/tmp/bin"),
        state.join("ide/project/p1/server-data/bin"),
        state.join("tools/bin"),
        temp.path().join("bin"),
        short.path().join("bin"),
    ];
    open.iter().for_each(|folder| {
        planted(folder);
    });
    let anyone = root.join("anyone/bin");
    planted(&anyone);
    fs::set_permissions(&anyone, fs::Permissions::from_mode(0o777)).unwrap();
    symlink(other.join("bin"), home.join("led")).unwrap();
    symlink(&kept, other.join("turned")).unwrap();
    symlink(other.join("turned"), home.join("twice")).unwrap();
    open.extend([
        anyone,
        home.join("led"),
        home.join("twice"),
        home.join("not-there"),
    ]);

    let path = std::env::join_paths(open.iter().chain([&kept])).unwrap();
    let seed = host_finding_seed(&layout);
    let places = Places::engine(Some(state), None, Some(home), Some(&path), seed);
    let looked = looked_in(&places, [&project, state]);

    let of_ours: Vec<_> = looked
        .iter()
        .filter(|each| each.starts_with(&root))
        .collect();
    assert_eq!(of_ours, [&kept]);
    for folder in &open {
        assert!(!looked.contains(folder), "{}", folder.display());
    }
    if cfg!(target_os = "macos") {
        let brew = PathBuf::from("/opt/homebrew/bin");
        assert_eq!(looked.contains(&brew), brew.is_dir());
    }
    fs::remove_file(kept.join("ssh")).unwrap();
    let found = Command::new("/bin/sh")
        .args(["-c", "command -v ssh"])
        .env("PATH", std::env::join_paths(looked).unwrap())
        .output()
        .unwrap();
    let found = PathBuf::from(String::from_utf8(found.stdout).unwrap().trim());
    assert!(!open.iter().any(|folder| found.starts_with(folder)));
}
