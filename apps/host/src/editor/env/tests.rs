use super::*;
use std::process::Command;

fn pairs(names: &[&str]) -> Vec<(OsString, OsString)> {
    names.iter().map(|name| (name.into(), "x".into())).collect()
}

fn names(env: &[(OsString, OsString)]) -> Vec<&str> {
    env.iter().map(|(name, _)| name.to_str().unwrap()).collect()
}

#[test]
fn no_key_or_socket_of_the_host_reaches_the_server() {
    let mut source = pairs(&[
        "PATH",
        "LC_CTYPE",
        "LC_evil",
        "ANTHROPIC_API_KEY",
        "SSH_AUTH_SOCK",
        "CRAZYAGENT_HOME",
        "GIT_CONFIG_GLOBAL",
    ]);
    source.push(("HOME".into(), "x".repeat(VALUE_BYTES_MAX + 1).into()));
    let env = server(source, Path::new("/s/locked"), AgentAccess::Full, None);
    assert_eq!(
        names(&env),
        ["LC_CTYPE", "PATH", LOCKED_VARIABLE, ACCESS_VARIABLE]
    );
}

#[test]
fn confined_git_runs_hooks_only_when_the_owner_let_it() {
    let held = tempfile::tempdir().unwrap();
    let project = std::fs::canonicalize(held.path()).unwrap().join("project");
    let hook = project.join(".git/hooks/pre-commit");
    let config = held.path().join("gitconfig");
    std::fs::write(
        &config,
        git_config(Some(("A \"B\" \\C", "a@example.invalid"))),
    )
    .unwrap();
    let ceiling = ceiling(&project).unwrap();
    let made = Command::new("/usr/bin/git")
        .args(["init", "-q"])
        .arg(&project)
        .status()
        .unwrap();
    assert!(made.success());
    std::fs::write(&hook, "#!/bin/sh\ntouch ran\n").unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    for hooks in [false, true] {
        let git = Git {
            ceiling: &ceiling,
            config: &config,
            hooks,
        };
        let env = server(
            pairs(&[]),
            Path::new("/s/locked"),
            AgentAccess::Sandboxed,
            Some(git),
        );
        let commit = Command::new("/usr/bin/git")
            .args(["commit", "-q", "--allow-empty", "-m", "x"])
            .env_clear()
            .envs(env)
            .current_dir(&project)
            .status()
            .unwrap();
        assert!(commit.success());
        assert_eq!(project.join("ran").exists(), hooks);
    }
    let author = Command::new("/usr/bin/git")
        .args(["log", "-1", "--format=%an"])
        .current_dir(&project)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(author.stdout).unwrap(), "A \"B\" \\C\n");
}

#[test]
fn a_folder_the_ceiling_cannot_hold_is_refused() {
    assert_eq!(
        ceiling(Path::new("/a:b")),
        Err("editor_project_folder_invalid")
    );
}
