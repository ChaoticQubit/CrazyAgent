#![allow(dead_code)]
use kernel_sandbox::linux::launch::LinuxSandbox;
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::profile::{ProjectSandbox, command::Sandbox};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

pub const HELPER: &str = env!("CARGO_BIN_EXE_crazyagent-landlock");

pub struct Case {
    _temp: tempfile::TempDir,
    pub project: PathBuf,
    pub home: PathBuf,
    pub tmp: PathBuf,
    pub outside: PathBuf,
}

pub fn case() -> Case {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let project = root.join("project");
    let home = root.join("agent").join("home");
    let tmp = root.join("agent").join("tmp");
    let outside = root.join("outside");
    let git = project.join(".git");
    for directory in [
        &project,
        &home,
        &tmp,
        &outside,
        &project.join("context"),
        &project.join("worktrees"),
        &git.join("hooks"),
        &git.join("objects"),
        &git.join("modules"),
    ] {
        fs::create_dir_all(directory).unwrap();
    }
    fs::write(project.join("context").join("brief.md"), "brief\n").unwrap();
    fs::write(git.join("config"), "[core]\n").unwrap();
    fs::write(outside.join("fixture.txt"), "outside fixture\n").unwrap();
    std::os::unix::fs::symlink(&outside, project.join("link")).unwrap();
    Case {
        _temp: temp,
        project,
        home,
        tmp,
        outside,
    }
}

pub fn policy(case: &Case, network: SandboxNetwork) -> ProjectSandbox {
    ProjectSandbox::new(
        &crazyagent::sandbox::PROFILE_HOOKS,
        &case.project,
        &case.home,
        &case.tmp,
        network,
    )
    .unwrap()
}

/// The plain Landlock backend for a policy: detection with no bubblewrap to look for, so a
/// row about that backend holds on a machine that would otherwise nest the agent. Input:
/// the policy. Output: the sandbox, which each row then asserts is Landlock.
pub fn pinned(sandbox: ProjectSandbox) -> LinuxSandbox {
    LinuxSandbox::detect_among(sandbox, Path::new(HELPER), &[]).unwrap()
}

pub fn quoted(path: &Path) -> String {
    format!("'{}'", path.display())
}

pub fn run(sandbox: &dyn Sandbox, case: &Case, script: &str) -> Output {
    let mut harness = Command::new("/bin/sh");
    harness
        .arg("-c")
        .arg(script)
        .current_dir(case.project.join("worktrees"));
    kernel_processes::spawn_gate::output(
        sandbox
            .wrap(&harness)
            .unwrap()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped()),
    )
    .unwrap()
}
