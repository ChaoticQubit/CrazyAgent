use super::seatbelt::engine_secrets_in;
use crate::error::SandboxError;
use crate::test_hooks::STAND_IN;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const RECORDS: &str = "stand-in-records";

/// A fresh engine root in a scratch folder. Input: none. Output: the scratch folder, kept
/// alive by the caller, and the canonical engine root inside it.
fn engine_root() -> (tempfile::TempDir, PathBuf) {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap().join("engine");
    fs::create_dir(&root).unwrap();
    (scratch, root)
}

/// Makes a folder with a mode and that many empty files. Inputs: the folder, its mode and the
/// count of files. Output: none.
fn filled(folder: &Path, mode: u32, entries: usize) {
    fs::create_dir(folder).unwrap();
    fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
    for at in 0..entries {
        fs::write(folder.join(format!("record-{at}")), "").unwrap();
    }
}

/// An engine record folder, a plain 0700 folder of the engine's own named by the hooks, is
/// never a socket place, so one past the entry bound no longer refuses every guarded launch.
#[test]
fn a_record_folder_past_the_entry_bound_keeps_the_engine_guard() {
    let (_scratch, root) = engine_root();
    let records = root.join(RECORDS);
    filled(&records, 0o700, 1025);
    let secrets = engine_secrets_in(&STAND_IN, &root);
    assert!(
        matches!(&secrets, Ok(secrets) if !secrets.contains(&records)),
        "{secrets:?}"
    );
}

/// A listed engine folder past the entry bound is refused with a line that names it, so the
/// owner can tell which folder to clear.
#[test]
fn an_engine_folder_past_the_entry_bound_is_refused_by_name() {
    let (_scratch, root) = engine_root();
    filled(&root.join("full"), 0o700, 1025);
    let refused = engine_secrets_in(&STAND_IN, &root);
    let named = "engine folder full holds more than 1024 entries";
    assert!(
        matches!(&refused, Err(SandboxError::Invalid(reason)) if reason == named),
        "{refused:?}"
    );
}

/// A folder under a record folder's name that others may write is listed as any engine
/// folder is: a socket in it makes it an engine secret.
#[test]
fn a_record_named_folder_others_may_write_is_still_searched_for_sockets() {
    let (_scratch, root) = engine_root();
    let records = root.join(RECORDS);
    filled(&records, 0o770, 1);
    let _socket = kernel_processes::spawn_gate::bind_unix_std(records.join("s")).unwrap();
    let secrets = engine_secrets_in(&STAND_IN, &root);
    assert!(
        matches!(&secrets, Ok(secrets) if secrets.contains(&records)),
        "{secrets:?}"
    );
}

/// A link under a record folder's name is checked as any entry is: it is never followed,
/// so the folder it names is no socket place, as before.
#[test]
fn a_record_named_link_is_checked_as_any_entry() {
    let (_scratch, root) = engine_root();
    let target = root.parent().unwrap().join("elsewhere");
    filled(&target, 0o700, 1);
    let _socket = kernel_processes::spawn_gate::bind_unix_std(target.join("s")).unwrap();
    let records = root.join(RECORDS);
    std::os::unix::fs::symlink(&target, &records).unwrap();
    let secrets = engine_secrets_in(&STAND_IN, &root);
    assert!(
        matches!(&secrets, Ok(secrets) if !secrets.contains(&records)),
        "{secrets:?}"
    );
}

/// The refusal of a full engine folder gives a launch its own code and tells the owner the
/// folder and the step to take; any other invalid sandbox keeps the plain code and line.
#[test]
fn a_full_engine_folder_names_its_own_code_and_the_owner_s_step() {
    let (_scratch, root) = engine_root();
    filled(&root.join("full"), 0o700, 1025);
    let refused = engine_secrets_in(&STAND_IN, &root).unwrap_err();
    assert_eq!(crate::lines::invalid_code(&refused), "engine_folder_full");
    assert_eq!(
        crate::lines::launch_refused_line(&refused),
        "The engine folder full holds more than 1024 entries, so agents cannot start. Remove \
         entries you no longer need from it, then start again."
    );
    let other = crate::error::invalid("engine folder full of agents");
    assert_eq!(crate::lines::invalid_code(&other), "sandbox_refused");
    assert_eq!(
        crate::lines::launch_refused_line(&other),
        "the agent sandbox could not be set up"
    );
}

/// A project folder, agent home and temp folder for a guarded build, beside an engine root
/// holding its database. Input: the engine root. Output: the home and the temp folder.
fn agent_folders(root: &Path) -> (PathBuf, PathBuf) {
    fs::write(root.join("engine.db"), "engine secret\n").unwrap();
    let agent = root.parent().unwrap().join("agent");
    let (home, tmp) = (agent.join("home"), agent.join("tmp"));
    for folder in [&home, &tmp] {
        fs::create_dir_all(folder).unwrap();
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    (home, tmp)
}

/// The engine refusal code a guarded build of a project folder gets, or none when the
/// build is accepted. Inputs: the project folder, the agent home and temp folder and the
/// engine root. Output: the code.
fn guarded_code(project: &Path, home: &Path, tmp: &Path, root: &Path) -> Option<&'static str> {
    let network = super::SandboxNetwork::Only(Vec::new());
    super::ProjectSandbox::new(&STAND_IN, project, home, tmp, network)
        .and_then(|sandbox| sandbox.guard_engine(&crate::engine_root::fixture_root(root).unwrap()))
        .err()
        .map(|error| crate::lines::invalid_code(&error))
}

/// A project folder that is one of the engine's record folders, or the engine root itself,
/// is refused by its own code: either would let the agent write the engine's own state.
#[test]
fn a_project_folder_in_or_at_the_engine_root_is_refused_by_its_own_code() {
    let (_scratch, root) = engine_root();
    let (home, tmp) = agent_folders(&root);
    let records = root.join(RECORDS);
    filled(&records, 0o700, 1);
    let deeper = records.join("project");
    fs::create_dir(&deeper).unwrap();
    for project in [&records, &deeper, &root] {
        assert_eq!(
            guarded_code(project, &home, &tmp, &root),
            Some("project_in_engine_folder"),
            "{}",
            project.display()
        );
    }
    let outside = root.parent().unwrap().join("project");
    fs::create_dir(&outside).unwrap();
    assert_eq!(guarded_code(&outside, &home, &tmp, &root), None);
}

/// A project folder named through a link into the engine root is refused: the link itself
/// is no canonical root, and the folder it resolves to, which callers pass, gets the engine
/// folder's code.
#[test]
fn a_project_folder_linked_into_the_engine_root_is_refused() {
    let (_scratch, root) = engine_root();
    let (home, tmp) = agent_folders(&root);
    let records = root.join(RECORDS);
    filled(&records, 0o700, 1);
    let link = root.parent().unwrap().join("linked-project");
    std::os::unix::fs::symlink(&records, &link).unwrap();
    assert!(guarded_code(&link, &home, &tmp, &root).is_some());
    let resolved = link.canonicalize().unwrap();
    assert_eq!(resolved, records);
    assert_eq!(
        guarded_code(&resolved, &home, &tmp, &root),
        Some("project_in_engine_folder")
    );
}

/// A scratch the engine made in its own engine folder is the one project root its guard
/// lets sit there, while the same folder built as a plain project root is refused, so only
/// a folder the engine made for the run becomes a project root inside the engine folder.
#[test]
fn an_engine_scratch_passes_its_own_guard_and_the_same_folder_as_a_plain_root_does_not() {
    let (_scratch, root) = engine_root();
    let (home, tmp) = agent_folders(&root);
    let made = crate::engine_scratch::EngineScratch::make(
        &STAND_IN,
        &root,
        &["research", "agents", "run"],
        "work",
    )
    .unwrap();
    let network = super::SandboxNetwork::Only(Vec::new());
    let guarded = super::ProjectSandbox::in_engine_scratch(&STAND_IN, &made, &home, &tmp, network)
        .and_then(|sandbox| {
            sandbox.guard_engine(&crate::engine_root::fixture_root(&root).unwrap())
        });
    assert!(guarded.is_ok(), "{:?}", guarded.err());
    assert_eq!(
        guarded_code(made.path(), &home, &tmp, &root),
        Some("project_in_engine_folder")
    );
}

/// Only a scratch the engine made is written whole: neither an agent's project nor the git that
/// adds worktrees to one is, not even over a folder that lies where a scratch does.
#[test]
fn only_an_engine_scratch_is_written_whole() {
    let (_scratch, root) = engine_root();
    let (home, tmp) = agent_folders(&root);
    let made =
        crate::engine_scratch::EngineScratch::make(&STAND_IN, &root, &["setup"], "check").unwrap();
    let network = || super::SandboxNetwork::Only(Vec::new());
    let scratch =
        super::ProjectSandbox::in_engine_scratch(&STAND_IN, &made, &home, &tmp, network()).unwrap();
    assert!(scratch.writes_whole_root());
    let plain = super::ProjectSandbox::new(&STAND_IN, made.path(), &home, &tmp, network()).unwrap();
    assert!(!plain.writes_whole_root());
    assert!(!plain.adding_worktrees().writes_whole_root());
}

/// A scratch made in a runtime folder is refused when guarded against the wider engine
/// root around it: the exemption holds only for the engine folder it was made in.
#[test]
fn an_engine_scratch_guarded_against_another_engine_folder_is_refused() {
    let (_scratch, outer) = engine_root();
    let runtime = outer.join("runtime");
    fs::create_dir(&runtime).unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(runtime.join("engine.db"), "engine secret\n").unwrap();
    let (home, tmp) = agent_folders(&outer);
    let made = crate::engine_scratch::EngineScratch::make(&STAND_IN, &runtime, &["setup"], "check")
        .unwrap();
    let network = super::SandboxNetwork::Only(Vec::new());
    let refused = super::ProjectSandbox::in_engine_scratch(&STAND_IN, &made, &home, &tmp, network)
        .and_then(|sandbox| {
            sandbox
                .guard_engine_around(&crate::engine_root::fixture_root(&outer).unwrap(), &runtime)
        })
        .err()
        .map(|error| crate::lines::invalid_code(&error));
    assert_eq!(refused, Some("project_in_engine_folder"));
}

/// A guarded build of a project folder beside an engine root holding its database and one
/// record folder. Input: the engine root. Output: the project folder and the guarded build.
fn guarded_beside(root: &Path) -> (PathBuf, super::ProjectSandbox) {
    let (home, tmp) = agent_folders(root);
    filled(&root.join(RECORDS), 0o700, 1);
    let project = root.parent().unwrap().join("project");
    fs::create_dir(&project).unwrap();
    let network = super::SandboxNetwork::Only(Vec::new());
    let sandbox = super::ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network)
        .and_then(|sandbox| sandbox.guard_engine(&crate::engine_root::fixture_root(root).unwrap()))
        .unwrap();
    (project, sandbox)
}

/// The refusal reason of an install. Inputs: the build and the profile path. Output: the
/// reason the install was refused with.
fn install_reason(sandbox: &super::ProjectSandbox, profile: &Path) -> String {
    match sandbox.install(profile) {
        Err(SandboxError::Invalid(reason)) => reason,
        other => panic!("expected an Invalid refusal, got {other:?}"),
    }
}

/// The engine folder swapped for a link to the project folder after the guard refuses the
/// install: the guard judged the project by the engine walks the build holds, and the
/// install walks each engine secret again, which now leads into the project.
#[test]
fn an_engine_folder_swapped_for_a_link_to_the_project_after_the_guard_refuses_the_install() {
    let (scratch, root) = engine_root();
    let (project, sandbox) = guarded_beside(&root);
    fs::rename(&root, root.with_file_name("engine.old")).unwrap();
    std::os::unix::fs::symlink(&project, &root).unwrap();
    let reason = install_reason(&sandbox, &scratch.path().join("agent.sb"));
    assert_eq!(reason, crate::paths::SECRET_ROOT_REFUSED);
}

/// The project folder swapped for a link into the engine after the guard refuses the
/// install: the guard judged the project by its kept walk, and the install walks it again
/// and finds another folder there.
#[test]
fn a_project_folder_swapped_for_a_link_into_the_engine_after_the_guard_refuses_the_install() {
    let (scratch, root) = engine_root();
    let (project, sandbox) = guarded_beside(&root);
    fs::rename(&project, project.with_file_name("project.old")).unwrap();
    std::os::unix::fs::symlink(root.join(RECORDS), &project).unwrap();
    let reason = install_reason(&sandbox, &scratch.path().join("agent.sb"));
    assert_eq!(reason, crate::paths::GRANT_CHANGED);
}

/// With no held walk that names the engine folder, the project check answers that the
/// project sits in it, so the guard refuses rather than lets a project through unjudged.
#[test]
fn a_project_check_with_no_held_engine_walk_fails_closed() {
    let (_scratch, root) = engine_root();
    let outside = root.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    let owner = crate::paths::owner_home().unwrap();
    let mut kept = crate::paths::Kept::of(&owner, &[], &[]).unwrap();
    assert!(kept.sits_in_engine(&outside, &root, &[]).unwrap());
    let elsewhere = vec![outside.join("not-in-the-engine")];
    assert!(kept.sits_in_engine(&outside, &root, &elsewhere).unwrap());
}

/// The around guard refuses, never panics, unless its runtime folder is canonical and one
/// folder directly in the engine root: a folder beside the root, one two folders down and
/// one named through a link in the root are each refused; the plain one passes.
#[test]
fn an_around_guard_refuses_a_runtime_folder_not_directly_in_its_engine_root() {
    let (scratch, root) = engine_root();
    let (home, tmp) = agent_folders(&root);
    let engine = crate::engine_root::EngineRoot::of_database(&root.join("engine.db")).unwrap();
    let project = scratch.path().canonicalize().unwrap().join("project");
    let runtime = root.join("runtime");
    let deep = runtime.join("deep");
    let beside = root.parent().unwrap().join("beside");
    for folder in [&project, &deep, &beside] {
        fs::create_dir_all(folder).unwrap();
    }
    let linked = root.join("linked");
    std::os::unix::fs::symlink(&runtime, &linked).unwrap();
    let around = |runtime: &Path| {
        let network = super::SandboxNetwork::Only(Vec::new());
        super::ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network)
            .and_then(|sandbox| sandbox.guard_engine_around(&engine, runtime))
            .map(|_| ())
    };
    for refused in [&beside, &deep, &linked] {
        let outcome = around(refused);
        assert!(
            matches!(&outcome, Err(SandboxError::Invalid(line))
                if line == "engine root must be the existing folder around the runtime"),
            "{refused:?}: {outcome:?}"
        );
    }
    assert!(around(&runtime).is_ok(), "{:?}", around(&runtime));
}

const LEASE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// Makes a folder with a mode, its parents first. Inputs: the folder and its mode. Output:
/// the folder.
fn folder_of(folder: PathBuf, mode: u32) -> PathBuf {
    fs::create_dir_all(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    folder
}

/// A master's lease worktree, `<engine>/worktrees/<64 lowercase hex>` with both folders
/// private, is the one project root the engine guard and the around guard of an owner
/// generation let sit in the engine folder.
#[test]
fn a_lease_worktree_in_the_engine_worktrees_folder_passes_both_guards() {
    let (_scratch, root) = engine_root();
    let (home, tmp) = agent_folders(&root);
    let lease = folder_of(folder_of(root.join("worktrees"), 0o700).join(LEASE), 0o700);
    assert_eq!(guarded_code(&lease, &home, &tmp, &root), None);
    let generation = folder_of(root.join("o0123abcd"), 0o700);
    let engine = crate::engine_root::EngineRoot::of_database(&root.join("engine.db")).unwrap();
    let network = super::SandboxNetwork::Only(Vec::new());
    let around = super::ProjectSandbox::new(&STAND_IN, &lease, &home, &tmp, network)
        .and_then(|sandbox| sandbox.guard_engine_around(&engine, &generation));
    assert!(around.is_ok(), "{around:?}");
}

/// Every other place in the engine folder stays refused by the project folder code: the
/// worktrees folder itself, a name of 63 characters or with an uppercase letter, a folder
/// below a lease, a lease-named folder beside the worktrees folder, a lease others may read
/// and a lease name that is a link.
#[test]
fn every_other_engine_place_than_a_private_lease_worktree_stays_refused() {
    let (scratch, root) = engine_root();
    let (home, tmp) = agent_folders(&root);
    let worktrees = folder_of(root.join("worktrees"), 0o700);
    let lease = folder_of(worktrees.join(LEASE), 0o700);
    let refused = [
        worktrees.clone(),
        folder_of(worktrees.join(&LEASE[1..]), 0o700),
        folder_of(
            worktrees.join(LEASE.replace('2', "d").to_uppercase()),
            0o700,
        ),
        folder_of(lease.join("x"), 0o700),
        folder_of(root.join("backups").join(LEASE), 0o700),
        folder_of(worktrees.join(LEASE.replace('0', "f")), 0o755),
    ];
    for project in &refused {
        assert_eq!(
            guarded_code(project, &home, &tmp, &root),
            Some("project_in_engine_folder"),
            "{}",
            project.display()
        );
    }
    let target = folder_of(scratch.path().canonicalize().unwrap().join("target"), 0o700);
    let linked = worktrees.join(LEASE.replace('1', "e"));
    std::os::unix::fs::symlink(&target, &linked).unwrap();
    assert!(guarded_code(&linked, &home, &tmp, &root).is_some());
}

/// A lease in a worktrees folder others may read stays refused: both folders on the way
/// must be private to this user.
#[test]
fn a_lease_in_a_worktrees_folder_others_may_read_stays_refused() {
    let (_scratch, root) = engine_root();
    let (home, tmp) = agent_folders(&root);
    let lease = folder_of(folder_of(root.join("worktrees"), 0o755).join(LEASE), 0o700);
    assert_eq!(
        guarded_code(&lease, &home, &tmp, &root),
        Some("project_in_engine_folder")
    );
}

/// A root swapped after it was named is refused by both guards with the root's own line: a
/// link to a decoy at its old path for the engine guard, and a fresh real folder there,
/// holding the same runtime folder name, for the around guard.
#[test]
fn both_guards_refuse_an_engine_root_swapped_after_it_was_named() {
    let refused = "engine root must be named by the engine database file";
    let network = || super::SandboxNetwork::Only(Vec::new());
    let (scratch, root) = engine_root();
    let (home, tmp) = agent_folders(&root);
    let engine = crate::engine_root::EngineRoot::of_database(&root.join("engine.db")).unwrap();
    let project = folder_of(
        scratch.path().canonicalize().unwrap().join("project"),
        0o700,
    );
    fs::rename(&root, root.with_file_name("moved")).unwrap();
    let decoy = folder_of(root.with_file_name("decoy"), 0o700);
    std::os::unix::fs::symlink(&decoy, &root).unwrap();
    let linked = super::ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network())
        .and_then(|sandbox| sandbox.guard_engine(&engine));
    assert!(
        matches!(&linked, Err(SandboxError::Invalid(line)) if line == refused),
        "{linked:?}"
    );
    fs::remove_file(&root).unwrap();
    let runtime = folder_of(root.join("o0123abcd"), 0o700);
    fs::write(root.join("engine.db"), "").unwrap();
    let around = super::ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network())
        .and_then(|sandbox| sandbox.guard_engine_around(&engine, &runtime));
    assert!(
        matches!(&around, Err(SandboxError::Invalid(line)) if line == refused),
        "{around:?}"
    );
}

/// The owner capability files an owner generation holds, one per owner client kind.
const OWNER_KEYS: [&str; 2] = ["owner-tui.cap", "owner-desktop.cap"];

/// A master agent's profile, guarded around its owner generation, names both owner capability
/// files of that generation as engine secrets, so a root granted over the generation still
/// denies them by name and not only by the profile's default.
#[test]
fn a_master_agent_profile_denies_the_owner_capability_files_by_name() {
    let (_scratch, root) = engine_root();
    let (home, tmp) = agent_folders(&root);
    let lease = folder_of(folder_of(root.join("worktrees"), 0o700).join(LEASE), 0o700);
    let generation = folder_of(root.join("o0123abcd"), 0o700);
    for key in OWNER_KEYS {
        fs::write(generation.join(key), "").unwrap();
    }
    let engine = crate::engine_root::EngineRoot::of_database(&root.join("engine.db")).unwrap();
    let network = super::SandboxNetwork::Only(Vec::new());
    let master = super::ProjectSandbox::new(&STAND_IN, &lease, &home, &tmp, network)
        .and_then(|sandbox| sandbox.guard_engine_around(&engine, &generation))
        .unwrap();
    let secrets = master.secret_paths();
    for key in OWNER_KEYS {
        assert!(
            secrets.contains(&generation.join(key)),
            "owner capability {key} named: {secrets:?}"
        );
    }
}
