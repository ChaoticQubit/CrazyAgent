use super::*;
use crate::test_hooks::STAND_IN;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;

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
