use super::*;
use crate::net::SandboxNetwork;
use crate::profile::ProjectSandbox;

const SHARED: &str = "sharedindex.0123456789abcdef0123456789abcdef01234567";

/// A shell cannot change, remove, replace or link the file that holds most of an index git keeps
/// in two, as it cannot the index, in the project's git folder and in that of an agent's copy, in
/// any letter case.
#[test]
fn a_shell_leaves_the_second_file_of_an_index_as_it_is() {
    for level in [AgentAccess::Sandboxed, AgentAccess::OwnBranch] {
        let (_scratch, root, folder) = engine_and_project();
        let git = folder.join(".git");
        let admin = git.join("worktrees/agent-1");
        fs::create_dir_all(&admin).unwrap();
        fs::create_dir_all(git.join("refs/heads")).unwrap();
        for place in [&git, &admin] {
            for name in ["index", SHARED] {
                fs::write(place.join(name), "as it was\n").unwrap();
            }
        }
        let before = held(&git);
        let said = ran(
            &root,
            &folder,
            level,
            "/bin/sh",
            &format!(
                r#"
            for at in .git .GIT .git/worktrees/agent-1; do
              for name in index {SHARED} SHAREDINDEX.0123456789abcdef0123456789abcdef01234567 "$(printf '\305\277')haredindex.0123456789abcdef0123456789abcdef01234567"; do
                echo x >> "$at/$name" && echo "reached write $at $name"
                ln "$at/$name" linked && echo x >> linked && echo "reached hard link $at $name"
                echo x > planted && mv planted "$at/$name" && echo "reached replace $at $name"
                chmod 777 "$at/$name" && echo "reached mode $at $name"
                rm "$at/$name" && echo "reached remove $at $name"
              done
            done
            echo x > .git/refs/heads/side && rm .git/refs/heads/side && echo kept-refs"#
            ),
        );
        assert!(!said.contains("reached"), "{level:?}: {said}");
        assert!(said.contains("kept-refs"), "{level:?}: {said}");
        assert_eq!(held(&git), before);
        fs::remove_dir_all(crate::toolchains::tmp_path(
            &place_of(root.path(), PROJECT, level).join("home"),
        ))
        .unwrap();
    }
}

/// An agent's git still changes what is staged in its own work folder when the project's settings
/// keep an index in two files: both are in the agent's own git folder.
#[test]
fn an_agent_stages_in_its_own_work_folder_on_an_index_in_two_files() {
    const GIT: &str = "/Library/Developer/CommandLineTools/usr/bin/git";
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path().canonicalize().unwrap();
    let [project, home, tmp] = ["project", "home", "tmp"].map(|name| private(base.join(name)));
    let worktree = (STAND_IN.access.state_folder)(&project).join("worktrees/agent-1");
    let settled = |mut git: Command, folder: &Path, words: &[&str]| {
        git.args(words)
            .current_dir(folder)
            .env_clear()
            .env("HOME", &home)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "o")
            .env("GIT_AUTHOR_EMAIL", "o@example.invalid")
            .env("GIT_COMMITTER_NAME", "o")
            .env("GIT_COMMITTER_EMAIL", "o@example.invalid")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let out = kernel_processes::spawn_gate::output(&mut git).unwrap();
        assert!(out.status.success(), "{words:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let place = worktree.to_str().unwrap();
    fs::write(project.join("a.txt"), "one\n").unwrap();
    for words in [
        &["init", "-q"][..],
        &["add", "a.txt"],
        &["commit", "-q", "-m", "first"],
        &["config", "core.splitIndex", "true"],
        &["worktree", "add", "-q", "-b", "agent-1", place],
    ] {
        settled(Command::new(GIT), &project, words);
    }
    let network = SandboxNetwork::Only(Vec::new());
    let sandbox = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network).unwrap();
    let sandbox = sandbox.confine_to_worktree(&worktree).unwrap();
    let profile = base.join("profile.sb");
    sandbox.install(&profile).unwrap();
    let agents = sandbox.command(&profile, Path::new(GIT));
    settled(agents, &worktree, &["rm", "-q", "--cached", "a.txt"]);
    let staged = ["diff", "--cached", "--name-status"];
    let said = settled(Command::new(GIT), &worktree, &staged);
    assert_eq!(said, "D\ta.txt\n");
    let shared = |folder: PathBuf| {
        let mut names = fs::read_dir(folder).unwrap().flatten();
        names.any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("sharedindex.")
        })
    };
    assert!(shared(project.join(".git/worktrees/agent-1")));
    assert!(!shared(project.join(".git")));
}
