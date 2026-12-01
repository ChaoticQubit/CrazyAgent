#![cfg(unix)]

use kernel_sandbox::error::SandboxError;
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::paths::SECRET_ROOT_REFUSED;
use kernel_sandbox::profile::ProjectSandbox;
use std::fs;
use std::path::PathBuf;

struct Case {
    _temp: tempfile::TempDir,
    root: PathBuf,
    runtime: PathBuf,
    project: PathBuf,
    home: PathBuf,
    tmp: PathBuf,
}

fn case() -> Case {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let runtime = root.join("runtime");
    let project = root.join("project");
    let home = runtime.join("team").join("agents").join("a").join("home");
    let tmp = runtime.join("team").join("agents").join("a").join("tmp");
    for directory in [&project, &home, &tmp] {
        fs::create_dir_all(directory).unwrap();
    }
    fs::create_dir_all(runtime.join("account-keys").join("inner")).unwrap();
    fs::write(runtime.join("engine.db"), "").unwrap();
    Case {
        _temp: temp,
        root,
        runtime,
        project,
        home,
        tmp,
    }
}

fn sandbox(case: &Case) -> ProjectSandbox {
    ProjectSandbox::new(
        &crazyagent::sandbox::PROFILE_HOOKS,
        &case.project,
        &case.home,
        &case.tmp,
        SandboxNetwork::Only(Vec::new()),
    )
    .unwrap()
}

fn guarded(case: &Case) -> ProjectSandbox {
    sandbox(case)
        .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap())
        .unwrap()
}

fn owner_home() -> PathBuf {
    let user = nix::unistd::User::from_uid(nix::unistd::getuid())
        .unwrap()
        .unwrap();
    user.dir.canonicalize().unwrap_or(user.dir)
}

fn walled(result: Result<ProjectSandbox, SandboxError>) {
    match result {
        Err(SandboxError::Invalid(reason)) => assert_eq!(reason, SECRET_ROOT_REFUSED),
        other => panic!("expected the secret wall refusal, got {other:?}"),
    }
}

#[test]
fn a_root_that_holds_an_owner_secret_is_refused_as_read_root_worktree_and_project() {
    let case = case();
    let home = owner_home();
    for root in [
        home.join(".config"),
        home.join(".config").join("git"),
        home.join("Library"),
    ] {
        walled(sandbox(&case).allow_read(&root));
        walled(sandbox(&case).allow_worktree(&root));
        walled(ProjectSandbox::new(
            &crazyagent::sandbox::PROFILE_HOOKS,
            &root,
            &case.home,
            &case.tmp,
            SandboxNetwork::Only(Vec::new()),
        ));
    }
}

#[test]
fn a_root_inside_an_owner_secret_is_refused() {
    let case = case();
    let home = owner_home();
    for root in [
        home.join(".ssh"),
        home.join(".ssh").join("keys"),
        home.join(".config").join("gh").join("hosts"),
        home.join(".aws").join("cli"),
        home.join("Library").join("Keychains").join("login"),
    ] {
        walled(sandbox(&case).allow_read(&root));
        walled(sandbox(&case).allow_worktree(&root));
        walled(ProjectSandbox::new(
            &crazyagent::sandbox::PROFILE_HOOKS,
            &case.project,
            &root,
            &case.tmp,
            SandboxNetwork::Only(Vec::new()),
        ));
    }
}

#[test]
fn a_root_that_holds_engine_secrets_is_refused_in_either_order() {
    let case = case();
    walled(guarded(&case).allow_read(&case.runtime));
    walled(guarded(&case).allow_worktree(&case.runtime));
    walled(
        sandbox(&case)
            .allow_read(&case.runtime)
            .unwrap()
            .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap()),
    );
    walled(
        sandbox(&case)
            .allow_worktree(&case.runtime)
            .unwrap()
            .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap()),
    );
    walled(
        ProjectSandbox::new(
            &crazyagent::sandbox::PROFILE_HOOKS,
            &case.root,
            &case.home,
            &case.tmp,
            SandboxNetwork::Only(Vec::new()),
        )
        .unwrap()
        .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap()),
    );
}

#[test]
fn a_root_inside_an_engine_secret_is_refused_in_either_order() {
    let case = case();
    let inner = case.runtime.join("account-keys").join("inner");
    let keys = case.runtime.join("account-keys");
    for root in [&keys, &inner] {
        walled(guarded(&case).allow_read(root));
        walled(guarded(&case).allow_worktree(root));
        walled(
            sandbox(&case)
                .allow_read(root)
                .unwrap()
                .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap()),
        );
    }
    walled(
        ProjectSandbox::new(
            &crazyagent::sandbox::PROFILE_HOOKS,
            &case.project,
            &inner,
            &case.tmp,
            SandboxNetwork::Only(Vec::new()),
        )
        .unwrap()
        .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap()),
    );
}

/// The engine's native sign-in profiles folder is an engine secret like the saved account
/// keys: no read root or worktree may be it or sit inside one of its profiles, in either
/// order, and the guarded sandbox names it among its secret paths.
#[test]
fn the_native_profiles_folder_is_an_engine_secret_no_root_may_cover() {
    let case = case();
    let profiles = case.runtime.join("native-profiles");
    let profile = profiles.join("a".repeat(64));
    fs::create_dir_all(profile.join("home")).unwrap();
    for root in [&profiles, &profile] {
        walled(guarded(&case).allow_read(root));
        walled(guarded(&case).allow_worktree(root));
        walled(
            sandbox(&case)
                .allow_read(root)
                .unwrap()
                .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap()),
        );
    }
    assert!(guarded(&case).secret_paths().contains(&profiles));
}

/// The folder of keys the owner entered for app plugins is an engine secret like the saved
/// account keys: no read root or worktree may be it or sit inside it, in either order, and
/// the guarded sandbox names it among its secret paths.
#[test]
fn the_plugin_keys_folder_is_an_engine_secret_no_root_may_cover() {
    let case = case();
    let keys = case.runtime.join("plugin-keys");
    let inner = keys.join("inner");
    fs::create_dir_all(&inner).unwrap();
    for root in [&keys, &inner] {
        walled(guarded(&case).allow_read(root));
        walled(guarded(&case).allow_worktree(root));
        walled(
            sandbox(&case)
                .allow_read(root)
                .unwrap()
                .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap()),
        );
    }
    assert!(guarded(&case).secret_paths().contains(&keys));
}

/// The folder of engine backups, which holds full copies of engine.db, the settings texts
/// kept with them and the dated copy a restore keeps of the data it replaces, account and
/// plugin keys included, is an engine secret like the saved account keys: no read root,
/// worktree or project may be it or sit inside one backup or dated copy in it, in either
/// order: a read root or worktree meets the secret wall, a project the refusal of a project
/// in the engine folder. The guarded sandbox names it among its secret paths.
#[test]
fn the_backups_folder_is_an_engine_secret_no_root_may_cover() {
    let case = case();
    let backups = case.runtime.join("backups");
    let backup = backups.join("upgrade");
    let replaced = backups.join("replaced-20261117T000000Z");
    fs::create_dir_all(&backup).unwrap();
    fs::write(backup.join("engine.db"), "").unwrap();
    fs::create_dir_all(replaced.join("account-keys")).unwrap();
    for root in [&backups, &backup, &replaced] {
        walled(guarded(&case).allow_read(root));
        walled(guarded(&case).allow_worktree(root));
        walled(
            sandbox(&case)
                .allow_read(root)
                .unwrap()
                .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap()),
        );
        let in_engine = ProjectSandbox::new(
            &crazyagent::sandbox::PROFILE_HOOKS,
            root,
            &case.home,
            &case.tmp,
            SandboxNetwork::Only(Vec::new()),
        )
        .unwrap()
        .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap());
        match in_engine {
            Err(SandboxError::Invalid(reason)) => assert_eq!(
                reason,
                kernel_sandbox::lines::project_in_engine_line(&case.runtime)
            ),
            other => panic!("expected the project in engine refusal, got {other:?}"),
        }
    }
    assert!(guarded(&case).secret_paths().contains(&backups));
}

/// CONFIGURED-HOMES-GUARD: the folder of configured SDK homes, where each keyed account's
/// home keeps its key, is an engine secret. No read root or worktree may be it, one home in
/// it or the engine root around it, in either order; the plain guard refuses an agent home
/// inside it; and the guarded sandbox names it among its secret paths.
#[test]
fn the_configured_sdk_homes_folder_is_an_engine_secret_no_root_may_cover() {
    let case = case();
    let homes = case.runtime.join("configured-sdk-homes");
    let home = homes.join("b".repeat(64));
    fs::create_dir_all(home.join(".backboard")).unwrap();
    for root in [&homes, &home] {
        walled(guarded(&case).allow_read(root));
        walled(guarded(&case).allow_worktree(root));
        walled(
            sandbox(&case)
                .allow_read(root)
                .unwrap()
                .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap()),
        );
    }
    walled(guarded(&case).allow_read(&case.runtime));
    walled(
        ProjectSandbox::new(
            &crazyagent::sandbox::PROFILE_HOOKS,
            &case.project,
            &home,
            &case.tmp,
            SandboxNetwork::Only(Vec::new()),
        )
        .unwrap()
        .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap()),
    );
    assert!(guarded(&case).secret_paths().contains(&homes));
}

#[test]
fn unrelated_roots_and_look_alike_names_still_pass() {
    let case = case();
    let harness = case.root.join("harness");
    let look_alike = case.runtime.join("account-keys-old");
    let sibling = case.runtime.join("research");
    let worktree = case.root.join("worktree");
    for directory in [&harness, &look_alike, &sibling, &worktree] {
        fs::create_dir_all(directory).unwrap();
    }
    let widened = guarded(&case)
        .allow_read(&harness)
        .unwrap()
        .allow_read(&look_alike)
        .unwrap()
        .allow_read(&sibling)
        .unwrap()
        .allow_worktree(&worktree)
        .unwrap();
    assert_eq!(
        widened.read_roots(),
        [harness.clone(), look_alike.clone(), sibling.clone()].as_slice()
    );
    let regrouped = sandbox(&case)
        .allow_read(&sibling)
        .unwrap()
        .allow_worktree(&worktree)
        .unwrap()
        .guard_engine(&kernel_sandbox::engine_root::fixture_root(&case.runtime).unwrap())
        .unwrap();
    assert_eq!(regrouped.read_roots(), [sibling].as_slice());
    let secrets = regrouped.secret_paths();
    assert!(secrets.contains(&case.runtime.join("engine.db")));
    assert!(secrets.contains(&case.runtime.join("account-keys")));
    assert!(secrets.contains(&owner_home().join(".config").join("gh")));
    for root in regrouped.writable_roots().chain(regrouped.read_roots()) {
        assert!(
            secrets
                .iter()
                .all(|secret| !root.starts_with(secret) && !secret.starts_with(root)),
            "{}",
            root.display()
        );
    }
}
