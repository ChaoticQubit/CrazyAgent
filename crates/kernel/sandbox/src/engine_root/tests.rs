use super::EngineRoot;
use crate::error::SandboxError;
use std::fs;
use std::path::PathBuf;

/// A scratch folder holding one engine folder. Input: none. Output: the scratch folder, kept
/// alive by the caller, and the canonical engine folder inside it.
fn engine_folder() -> (tempfile::TempDir, PathBuf) {
    let scratch = tempfile::tempdir().unwrap();
    let folder = scratch.path().canonicalize().unwrap().join("engine");
    fs::create_dir(&folder).unwrap();
    (scratch, folder)
}

/// A real engine database names its canonical folder as the engine root.
#[test]
fn a_real_engine_database_names_its_canonical_folder() {
    let (_scratch, folder) = engine_folder();
    fs::write(folder.join("engine.db"), "").unwrap();
    let root = EngineRoot::of_database(&folder.join("engine.db")).unwrap();
    assert_eq!(root.path(), folder);
    let spelled = folder.join("..").join("engine").join("engine.db");
    assert_eq!(EngineRoot::of_database(&spelled).unwrap().path(), folder);
}

/// Only a regular file named as the engine database names an engine root: another name, a
/// folder, a link to a real database and a missing file are each refused as invalid.
#[test]
fn any_path_but_a_real_engine_database_is_refused() {
    let (scratch, folder) = engine_folder();
    let other = folder.join("other.db");
    fs::write(&other, "").unwrap();
    let as_folder = scratch.path().join("folder");
    fs::create_dir_all(as_folder.join("engine.db")).unwrap();
    let real = scratch.path().join("real");
    fs::create_dir(&real).unwrap();
    fs::write(real.join("engine.db"), "").unwrap();
    let linked = scratch.path().join("linked");
    fs::create_dir(&linked).unwrap();
    std::os::unix::fs::symlink(real.join("engine.db"), linked.join("engine.db")).unwrap();
    for database in [
        other,
        as_folder.join("engine.db"),
        linked.join("engine.db"),
        folder.join("engine.db"),
    ] {
        let refused = EngineRoot::of_database(&database);
        assert!(
            matches!(refused, Err(SandboxError::Invalid(_))),
            "{database:?}: {refused:?}"
        );
    }
}
