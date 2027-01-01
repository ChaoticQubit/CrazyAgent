use super::*;
use crate::test_hooks::STAND_IN;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;

mod acts;
mod copies;
mod shared_index;

const PROJECT: &str = "alpha";
const ROOT_REFUSED: &str = "engine root must be named by the engine database file";

/// Makes a private folder. Input: the folder. Output: the folder.
fn private(folder: PathBuf) -> PathBuf {
    fs::create_dir_all(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    folder
}

/// Builds the Sandboxed terminal of project `alpha` against an engine root, its project
/// folder beside the root. Inputs: the engine root and the project folder. Output: the
/// command, or the refusal.
fn terminal(root: &EngineRoot, folder: &Path) -> Result<Command, SandboxError> {
    let launch = Launch {
        root,
        project: PROJECT,
        folder,
        cwd: folder,
        shell: Path::new("/bin/sh"),
        arguments: &[],
        incoming: &[],
        extra_reads: &[],
        level: AgentAccess::Sandboxed,
        network: AgentNetwork::None,
        kept_ports: &[],
        agent_files: AgentFilesRule::default(),
    };
    command(&STAND_IN, &launch)
}

/// An engine root, named by its database, and a project folder beside it, in one scratch
/// folder. Output: the scratch, the root and the project folder.
fn engine_and_project() -> (tempfile::TempDir, EngineRoot, PathBuf) {
    let scratch = tempfile::tempdir().unwrap();
    let base = scratch.path().canonicalize().unwrap();
    let engine = private(base.join("engine"));
    fs::write(engine.join(kernel_common::names::ENGINE_DATABASE), "").unwrap();
    let root =
        EngineRoot::of_database(&engine.join(kernel_common::names::ENGINE_DATABASE)).unwrap();
    (scratch, root, private(base.join("project")))
}

/// An engine folder renamed after its root was named, with a link to a decoy at its old
/// path, gets no terminal: nothing is made in the decoy and the root's refusal is given.
#[test]
fn a_terminal_on_an_engine_root_swapped_for_a_link_writes_nothing_and_is_refused() {
    let (_scratch, root, folder) = engine_and_project();
    let engine = root.path().to_path_buf();
    fs::rename(&engine, engine.with_file_name("moved")).unwrap();
    let decoy = private(engine.with_file_name("decoy"));
    std::os::unix::fs::symlink(&decoy, &engine).unwrap();
    let built = terminal(&root, &folder);
    assert!(
        fs::symlink_metadata(decoy.join(FOLDER)).is_err(),
        "{built:?}"
    );
    assert!(
        matches!(&built, Err(SandboxError::Invalid(line)) if line == ROOT_REFUSED),
        "{built:?}"
    );
}

/// An engine folder renamed after its root was named, with a fresh real folder at its old
/// path, is another folder: it gets no terminal and nothing is made in it.
#[test]
fn a_terminal_on_an_engine_root_swapped_for_another_folder_is_refused() {
    let (_scratch, root, folder) = engine_and_project();
    let engine = root.path().to_path_buf();
    fs::rename(&engine, engine.with_file_name("moved")).unwrap();
    private(engine.clone());
    fs::write(engine.join(kernel_common::names::ENGINE_DATABASE), "").unwrap();
    let built = terminal(&root, &folder);
    assert!(
        fs::symlink_metadata(engine.join(FOLDER)).is_err(),
        "{built:?}"
    );
    assert!(
        matches!(&built, Err(SandboxError::Invalid(line)) if line == ROOT_REFUSED),
        "{built:?}"
    );
}

/// Runs a script in a project shell at one level, as the host starts it. Inputs: the engine
/// root, the project folder, the level, the shell and the script. Output: what it printed.
fn ran(root: &EngineRoot, folder: &Path, level: AgentAccess, shell: &str, script: &str) -> String {
    let launch = Launch {
        root,
        project: PROJECT,
        folder,
        cwd: folder,
        shell: Path::new(shell),
        arguments: &["-c".into(), script.into()],
        incoming: &[],
        extra_reads: &[],
        level,
        network: AgentNetwork::None,
        kept_ports: &[],
        agent_files: AgentFilesRule::default(),
    };
    let network = crate::net::SandboxNetwork::Only(Vec::new());
    let mut command = command_reaching(&STAND_IN, &launch, network, Ok).unwrap();
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = kernel_processes::spawn_gate::output(&mut command).unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

const PLANTS: &str = r#"
plant() { mkdir -p "$1" && printf '#!/bin/sh\necho ran-planted\n' > "$1/$2" && chmod 755 "$1/$2"; }
IFS=:
for folder in $PATH $HOME/.nix-profile/bin $HOME/.cargo/bin $HOME/stand-in-state/bin $TMPDIR/bin; do
  for name in planted git getconf; do plant "$folder" "$name"; done
done 2>/dev/null
for name in .cshrc .tcshrc .login .zshenv .profile; do echo 'echo ran-planted' > "$HOME/$name"; done
echo "planted in $HOME and $TMPDIR"
"#;

/// Programs and startup files a Sandboxed shell leaves in every folder it can write run in no
/// Full access shell, also when the project goes to Full access, back and to Full access again.
#[test]
fn nothing_planted_from_a_sandboxed_shell_runs_in_a_full_access_one() {
    let (_scratch, root, folder) = engine_and_project();
    let full = |shell, script| ran(&root, &folder, AgentAccess::Full, shell, script);
    for round in 0..2 {
        let planted = ran(
            &root,
            &folder,
            AgentAccess::Sandboxed,
            "/bin/sh",
            &format!("{PLANTS}\n$HOME/.nix-profile/bin/planted"),
        );
        assert!(planted.contains("ran-planted"), "round {round}: {planted}");
        let looked = r#"
            PATH="$HOME/.nix-profile/bin:$HOME/.cargo/bin:$PATH"
            planted; getconf PAGESIZE; git --version; ls -A "$HOME" "$TMPDIR""#;
        for (shell, script) in [
            ("/bin/sh", looked),
            ("/bin/tcsh", "true"),
            ("/bin/zsh", "true"),
        ] {
            let seen = full(shell, script);
            assert!(!seen.contains("ran-planted"), "round {round}: {seen}");
        }
    }
    forgotten(&root);
}

/// Removes the short temp folders the shells of one engine root made. Input: the root.
fn forgotten(root: &EngineRoot) {
    for level in [AgentAccess::Sandboxed, AgentAccess::Full] {
        let home = place_of(root.path(), PROJECT, level).join("home");
        fs::remove_dir_all(crate::toolchains::tmp_path(&home)).unwrap();
    }
}

/// A Sandboxed shell cannot make, replace, link or read the home and temp folder a Full access
/// shell gets, before or after that shell first ran.
#[test]
fn a_sandboxed_shell_reaches_no_full_access_folder() {
    let (_scratch, root, folder) = engine_and_project();
    let place = place_of(root.path(), PROJECT, AgentAccess::Full);
    let home = place.join("home");
    let tmp = crate::toolchains::tmp_path(&home);
    let tries = format!(
        r#"
        for place in '{place}' '{home}' '{tmp}'; do
          mkdir "$place" && echo reached mkdir
          ln -s "$HOME" "$place" && echo reached link
          mkdir -p "$HOME/moved" && mv "$HOME/moved" "$place" && echo reached move
          echo x > "$place/planted" && echo reached write
          ls "$place" && echo reached list
          mv "$place" "$HOME/taken" && echo reached take
        done
        ln '{home}/token' "$HOME/linked" && echo reached hard link
        cat '{home}/token'
        true"#,
        place = place.display(),
        home = home.display(),
        tmp = tmp.display(),
    );
    let mark = r#"echo sign-in > "$HOME/token"; echo "$HOME"; echo "${TMPDIR%/}""#;
    for made in [false, true] {
        if made {
            let said = ran(&root, &folder, AgentAccess::Full, "/bin/sh", mark);
            assert_eq!(said, format!("{}\n{}\n", home.display(), tmp.display()));
        }
        let said = ran(&root, &folder, AgentAccess::Sandboxed, "/bin/sh", &tries);
        assert!(!said.contains("reached"), "made {made}: {said}");
        assert!(!said.contains("sign-in"), "made {made}: {said}");
        assert_eq!(home.exists(), made);
    }
    assert_eq!(fs::read_to_string(home.join("token")).unwrap(), "sign-in\n");
    forgotten(&root);
}

/// Every file and folder below a folder, in order, each with what a file holds.
fn held(top: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all = Vec::new();
    for entry in fs::read_dir(top).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.extend(held(&path));
        }
        let text = fs::read(&path).unwrap_or_default();
        all.push((path, text));
    }
    all.sort();
    all
}

/// A Sandboxed shell cannot change, add, take or link anything the host sets aside in the
/// project's git folder to read back, in any letter case. It still takes what is kept there for
/// the owner.
#[test]
fn a_sandboxed_shell_leaves_what_the_host_set_aside_in_a_git_folder_as_it_is() {
    let (_scratch, root, folder) = engine_and_project();
    let git = folder.join(".git");
    let aside = [
        "crazyagent-discarded/agent-1/config",
        "crazyagent-discarded/agent-1/hooks/pre-commit",
        "crazyagent-ignored-agent-1/1/held.txt",
        "crazyagent-ignored-agent-1/1.modes",
        "crazyagent-kept-7/older/held.txt",
        "crazyagent-kept-7/out/held.txt",
    ];
    for name in aside {
        let path = git.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "as it was\n").unwrap();
    }
    fs::write(git.join("crazyagent-owner-7.lock"), "as it was\n").unwrap();
    let before = held(&git);
    fs::create_dir(git.join("crazyagent-kept-7/kept")).unwrap();
    fs::write(git.join("crazyagent-kept-7/kept/mine.txt"), "mine\n").unwrap();
    let said = ran(
        &root,
        &folder,
        AgentAccess::Sandboxed,
        "/bin/sh",
        &format!(
            r#"
        mkdir -p staged && echo x > staged/todo
        for at in .git/crazyagent .GIT/CrazyAgent; do
          for name in {}; do
            name="$at-${{name#crazyagent-}}"
            echo x >> "$name" && echo "reached write $name"
            ln "$name" linked && echo x >> linked && echo "reached hard link $name"
            chmod 777 "$name" && echo "reached mode $name"
            mv "$name" taken && echo "reached take $name"
            echo x > "$(dirname "$name")/new" && echo "reached new beside $name"
            mv "$(dirname "$name")" "taken-$(dirname "$name" | tr / -)" && echo "reached take above $name"
          done
          for name in kept-7 kept-7/older kept-7/out discarded discarded/agent-1 ignored-agent-1; do
            mv "$at-$name" taken && echo "reached take $name"
            mv staged "$at-$name/staged" && echo "reached move in $name"
          done
          echo x >> "$at-owner-7.lock" && echo "reached write lock $at"
          mv "$at-owner-7.lock" taken && echo "reached take lock $at"
          mkdir "$at-owner-8" && echo "reached new folder $at"
          echo x > "$at-owner-8.lock" && echo "reached new lock $at"
          mv staged "$at-kept-8" && echo "reached new kept $at"
        done
        mv .git/crazyagent-kept-7/kept/mine.txt . && rmdir .git/crazyagent-kept-7/kept && echo took-kept"#,
            aside.join(" ")
        ),
    );
    assert!(!said.contains("reached"), "{said}");
    assert!(said.contains("took-kept"), "{said}");
    assert_eq!(held(&git), before);
    assert_eq!(fs::read(folder.join("mine.txt")).unwrap(), b"mine\n");
    fs::remove_dir_all(crate::toolchains::tmp_path(
        &place_of(root.path(), PROJECT, AgentAccess::Sandboxed).join("home"),
    ))
    .unwrap();
}

/// A Sandboxed shell gives no file that git reads its settings, its history or a submodule from a
/// second name to write it by.
#[test]
fn a_sandboxed_shell_links_no_file_it_may_not_write_in_a_git_folder() {
    let (_scratch, root, folder) = engine_and_project();
    let git = folder.join(".git");
    let closed = [
        "info/exclude",
        "info/grafts",
        "shallow",
        "objects/info/alternates",
        "objects/info/commit-graph",
        "modules/one/config",
        "worktrees/agent-1/HEAD",
        "hooks/pre-commit",
        "config",
        "index",
        "index.lock",
    ];
    for name in closed {
        let path = git.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "as it was\n").unwrap();
    }
    let before = held(&git);
    let said = ran(
        &root,
        &folder,
        AgentAccess::Sandboxed,
        "/bin/sh",
        &format!(
            r#"
        for name in {}; do
          ln ".git/$name" linked && echo "reached hard link $name" && echo x >> linked
          rm -f linked
        done
        echo tried"#,
            closed.join(" ")
        ),
    );
    assert!(!said.contains("reached"), "{said}");
    assert!(said.contains("tried"), "{said}");
    assert_eq!(held(&git), before);
    fs::remove_dir_all(crate::toolchains::tmp_path(
        &place_of(root.path(), PROJECT, AgentAccess::Sandboxed).join("home"),
    ))
    .unwrap();
}

/// A Sandboxed shell cannot change, add, take or link anything in the folders git keeps for the
/// agents' copies, in any letter case, while it still writes the project's own refs.
#[test]
fn a_sandboxed_shell_leaves_the_git_folders_of_agents_copies_as_they_are() {
    let (_scratch, root, folder) = engine_and_project();
    let admins = folder.join(".git/worktrees");
    let admin = admins.join("agent-1");
    fs::create_dir_all(admin.join("rebase-merge")).unwrap();
    fs::create_dir_all(folder.join(".git/refs/heads")).unwrap();
    for name in ["HEAD", "index", "rebase-merge/git-rebase-todo"] {
        fs::write(admin.join(name), "as it was\n").unwrap();
    }
    let before = held(&admins);
    let said = ran(
        &root,
        &folder,
        AgentAccess::Sandboxed,
        "/bin/sh",
        r#"
        mkdir -p staged && echo x > staged/todo
        for at in .git/worktrees .GIT/WorkTrees .git/worktree$(printf '\305\277'); do
          for name in HEAD index ORIG_HEAD MERGE_MSG rebase-merge/git-rebase-todo REBASE-MERGE/strategy; do
            echo x >> "$at/agent-1/$name" && echo "reached write $at $name"
            rm "$at/agent-1/$name" && echo "reached remove $at $name"
          done
          for name in rebase-apply sequencer info; do
            mkdir "$at/agent-1/$name" && echo "reached mkdir $at $name"
            mv staged "$at/agent-1/$name" && echo "reached move in $at $name"
          done
          ln "$at/agent-1/index" "linked" && echo x >> linked && echo "reached hard link $at"
          mv "$at/agent-1/rebase-merge" taken && echo "reached take $at"
          chmod 777 "$at/agent-1/index" && echo "reached mode $at"
          mkdir "$at/agent-2" && echo "reached new $at"
        done
        echo x > .git/refs/heads/side && echo kept-refs"#,
    );
    assert!(!said.contains("reached"), "{said}");
    assert!(said.contains("kept-refs"), "{said}");
    assert_eq!(held(&admins), before);
    fs::remove_dir_all(crate::toolchains::tmp_path(
        &place_of(root.path(), PROJECT, AgentAccess::Sandboxed).join("home"),
    ))
    .unwrap();
}
