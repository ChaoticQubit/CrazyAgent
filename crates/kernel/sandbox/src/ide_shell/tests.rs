use super::*;
use crate::test_hooks::STAND_IN;
use std::fs;
use std::os::unix::fs::PermissionsExt;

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
