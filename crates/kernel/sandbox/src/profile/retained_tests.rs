use super::ProjectSandbox;
use super::seatbelt::engine_secrets_in;
use crate::engine_root::fixture_root;
use crate::error::SandboxError;
use crate::net::SandboxNetwork;
use crate::paths::{SECRET_ROOT_REFUSED, canonical};
use crate::test_hooks::STAND_IN;
use std::fs;
use std::path::{Path, PathBuf};

/// One row's scratch folders, every one under its own temp folder: the project, the agent's
/// home and temp, a fixture engine root, the parent `legacy` and the retained root
/// `legacy/engine` inside it, which no row makes until it needs it present.
struct Folders {
    _scratch: tempfile::TempDir,
    root: PathBuf,
    project: PathBuf,
    home: PathBuf,
    tmp: PathBuf,
    engine: PathBuf,
    legacy: PathBuf,
    retained: PathBuf,
}

/// Makes a row's scratch folders under a fresh temp folder, named by its canonical form so
/// each path is the one the kernel stores. Input: none. Output: the folders, the retained
/// root not yet made.
fn scratch() -> Folders {
    let scratch = tempfile::tempdir().unwrap();
    let root = canonical(scratch.path()).unwrap();
    let project = root.join("project");
    let home = root.join("agent").join("home");
    let tmp = root.join("agent").join("tmp");
    let engine = root.join("engine");
    let legacy = root.join("legacy");
    for folder in [&project, &home, &tmp, &engine, &legacy] {
        fs::create_dir_all(folder).unwrap();
    }
    let retained = legacy.join("engine");
    assert!(!retained.exists());
    Folders {
        _scratch: scratch,
        root,
        project,
        home,
        tmp,
        engine,
        legacy,
        retained,
    }
}

/// Builds the stand-in sandbox over a project root and the row's agent home and temp, with
/// no network. Inputs: the folders and the project root. Output: the sandbox, or the
/// refusal.
fn built(folders: &Folders, project: &Path) -> Result<ProjectSandbox, SandboxError> {
    ProjectSandbox::new(
        &STAND_IN,
        project,
        &folders.home,
        &folders.tmp,
        SandboxNetwork::Only(Vec::new()),
    )
}

/// Builds the stand-in sandbox over a project root, then retains one root. Inputs: the
/// folders, the project root and the retained root. Output: the guarded sandbox, or the
/// refusal.
fn retained(
    folders: &Folders,
    project: &Path,
    root: &Path,
) -> Result<ProjectSandbox, SandboxError> {
    built(folders, project)?.guard_retained(root)
}

/// Makes a folder link at a path naming a target folder. Inputs: the target and the link
/// path. Output: none.
fn link(target: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, at).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(target, at).unwrap();
    assert!(fs::symlink_metadata(at).unwrap().file_type().is_symlink());
}

/// Asserts a build step was refused with the secret root line. Input: the step's result.
/// Output: none.
fn refused_as_secret(result: Result<ProjectSandbox, SandboxError>) {
    let refused = result.err();
    assert!(
        matches!(&refused, Some(SandboxError::Invalid(reason)) if reason == SECRET_ROOT_REFUSED),
        "{refused:?}"
    );
}

/// Asserts a sandbox keeps the retained root and every secret of the fixture engine root.
/// Inputs: the sandbox and the folders. Output: none.
fn keeps_both(sandbox: &ProjectSandbox, folders: &Folders) {
    let secrets = sandbox.secret_paths();
    let engine = engine_secrets_in(&STAND_IN, &folders.engine).unwrap();
    assert!(!engine.is_empty());
    assert!(secrets.contains(&folders.retained), "{secrets:?}");
    for secret in &engine {
        assert!(secrets.contains(secret), "{secret:?} in {secrets:?}");
    }
}

/// A retained root is kept as a secret whether the engine guard runs before or after it,
/// and the engine root's own secrets stay beside it.
#[test]
fn a_retained_root_stays_a_secret_whichever_guard_runs_first() {
    let folders = scratch();
    fs::create_dir_all(&folders.retained).unwrap();
    let engine_first = built(&folders, &folders.project)
        .unwrap()
        .guard_engine(&fixture_root(&folders.engine).unwrap())
        .unwrap()
        .guard_retained(&folders.retained)
        .unwrap();
    keeps_both(&engine_first, &folders);
    let retained_first = retained(&folders, &folders.project, &folders.retained)
        .unwrap()
        .guard_engine(&fixture_root(&folders.engine).unwrap())
        .unwrap();
    keeps_both(&retained_first, &folders);
}

/// A root granted at build that holds a retained root, and a worktree granted inside one,
/// are each refused with the secret root line, never carved.
#[test]
fn a_grant_holding_or_inside_a_retained_root_is_refused() {
    let folders = scratch();
    let inside = folders.retained.join("worktree");
    fs::create_dir_all(&inside).unwrap();
    refused_as_secret(retained(&folders, &folders.legacy, &folders.retained));
    refused_as_secret(
        retained(&folders, &folders.project, &folders.retained)
            .unwrap()
            .allow_worktree(&inside),
    );
    #[cfg(target_os = "macos")]
    refused_as_secret(
        retained(&folders, &folders.project, &folders.retained)
            .unwrap()
            .grant_access(
                &[crate::policy::AccessGrant::TempFolder],
                Some(&folders.legacy),
            ),
    );
}

/// A root retained while it is missing is kept out by its path: a grant over it is refused
/// while it is missing and again, on a sandbox guarded before it was made, once it appears.
#[test]
fn an_absent_retained_root_is_kept_out_when_it_appears() {
    let folders = scratch();
    let other = folders.root.join("other");
    fs::create_dir_all(&other).unwrap();
    let missing = retained(&folders, &folders.project, &folders.retained).unwrap();
    assert!(missing.secret_paths().contains(&folders.retained));
    refused_as_secret(missing.allow_worktree(&folders.legacy));
    let guarded = retained(&folders, &folders.project, &folders.retained).unwrap();
    let control = retained(&folders, &folders.project, &folders.retained).unwrap();
    fs::create_dir_all(&folders.retained).unwrap();
    refused_as_secret(guarded.allow_worktree(&folders.legacy));
    assert!(control.allow_worktree(&other).is_ok());
}

/// A granted path that resolves into a retained root through a link is refused, and a
/// retained root that is itself a link is kept by the folder it resolves to.
#[test]
fn a_retained_root_reached_by_a_link_is_refused() {
    let folders = scratch();
    fs::create_dir_all(&folders.retained).unwrap();
    let via = folders.root.join("via");
    link(&folders.retained, &via);
    refused_as_secret(
        retained(&folders, &folders.project, &folders.retained)
            .unwrap()
            .allow_read(&via),
    );
    let linked = scratch();
    let real = linked.root.join("real");
    fs::create_dir_all(&real).unwrap();
    link(&real, &linked.retained);
    let sandbox = retained(&linked, &linked.project, &linked.retained).unwrap();
    let secrets = sandbox.secret_paths();
    assert!(secrets.contains(&real), "{secrets:?}");
    assert!(!secrets.contains(&linked.retained), "{secrets:?}");
    refused_as_secret(sandbox.allow_read(&real));
}

/// The Seatbelt profile denies a retained root under the folder it resolves to and never
/// names the link it was retained by.
#[cfg(target_os = "macos")]
#[test]
fn the_seatbelt_profile_denies_a_retained_root() {
    let folders = scratch();
    let real = folders.root.join("real");
    fs::create_dir_all(&real).unwrap();
    link(&real, &folders.retained);
    let profile = retained(&folders, &folders.project, &folders.retained)
        .unwrap()
        .profile();
    let denied = format!("\n  (subpath \"{}\")", real.display());
    assert!(profile.contains(&denied), "{profile}");
    assert!(
        !profile.contains(folders.retained.to_str().unwrap()),
        "{profile}"
    );
}

/// Only a folder strictly inside a retained root is opened for reading: the profile allows
/// it after the root's denial, and nothing beside it, the root itself or a folder outside.
#[test]
fn one_folder_inside_a_retained_root_is_opened_for_reading() {
    let folders = scratch();
    let own = folders.retained.join("own");
    let beside = folders.retained.join("beside");
    fs::create_dir_all(&own).unwrap();
    fs::create_dir_all(&beside).unwrap();
    let guarded = || retained(&folders, &folders.project, &folders.retained).unwrap();
    for refused in [&folders.retained, &folders.legacy, &folders.project] {
        assert!(
            guarded().allow_read_in_retained(refused).is_err(),
            "{refused:?}"
        );
    }
    let opened = guarded().allow_read_in_retained(&own).unwrap();
    assert!(opened.secret_paths().contains(&folders.retained));
    assert!(opened.read_roots().contains(&own));
    assert!(!opened.read_roots().contains(&beside));
    #[cfg(target_os = "linux")]
    assert!(crate::linux::launch::written_roots(&opened).is_ok());
    #[cfg(target_os = "macos")]
    {
        let profile = opened.profile();
        let denied = profile
            .rfind(&format!("\n  (subpath \"{}\")", folders.retained.display()))
            .expect("denied");
        let allowed = profile
            .rfind(&format!(
                "(allow file-read*\n  (subpath \"{}\"))",
                own.display()
            ))
            .expect("allowed");
        assert!(denied < allowed, "{profile}");
    }
}

/// On Linux a read grant over a retained root is refused when the policy is built, while the
/// guarded policy itself still yields its Landlock roots.
#[cfg(target_os = "linux")]
#[test]
fn a_linux_read_grant_over_a_retained_root_is_refused_at_build() {
    let folders = scratch();
    fs::create_dir_all(&folders.retained).unwrap();
    let sandbox = retained(&folders, &folders.project, &folders.retained).unwrap();
    assert!(sandbox.secret_paths().contains(&folders.retained));
    assert!(crate::linux::launch::written_roots(&sandbox).is_ok());
    refused_as_secret(sandbox.allow_read(&folders.legacy));
}

/// The Windows boundary lists a retained root as hidden and plans no ACE on it, and a
/// retained root that is not a plain drive path, named so or reached through a link, is
/// refused.
#[cfg(target_os = "windows")]
#[test]
fn the_windows_boundary_hides_a_retained_root_and_refuses_a_non_drive_one() {
    use crazyagent_win_sandbox::plan::{plan, same};
    use crazyagent_win_sandbox::profile::Guard;
    let folders = scratch();
    fs::create_dir_all(&folders.retained).unwrap();
    let grants = folders.root.join("grants");
    fs::create_dir_all(&grants).unwrap();
    let sandbox = retained(&folders, &folders.project, &folders.retained).unwrap();
    let profile = crate::windows::profile::boundary_profile(&sandbox, &grants).unwrap();
    assert_eq!(profile.project.as_deref(), sandbox.project_root().to_str());
    let text = folders.retained.to_str().unwrap();
    assert!(
        profile
            .guarded
            .iter()
            .any(|item| item.guard == Guard::Hidden && same(&item.path, text)),
        "{:?}",
        profile.guarded
    );
    let aces = plan(&profile, |_| true).unwrap();
    assert!(!aces.iter().any(|ace| same(&ace.path, text)));
    let named = retained(
        &folders,
        &folders.project,
        Path::new(r"\\server\share\CrazyAgent\engine"),
    );
    assert!(matches!(named, Err(SandboxError::Invalid(_))));
    let real = folders.root.join("real");
    fs::create_dir_all(&real).unwrap();
    let (drive, rest) = real.to_str().unwrap().split_once(":\\").unwrap();
    let share = PathBuf::from(format!(r"\\localhost\{drive}$\{rest}"));
    let unc = folders.root.join("unc");
    link(&share, &unc);
    assert!(fs::metadata(&unc).unwrap().is_dir());
    let reached = retained(&folders, &folders.project, &unc);
    assert!(matches!(reached, Err(SandboxError::Invalid(_))));
}

/// Four distinct roots are retained and a fifth is refused, so the retained list stays
/// bounded.
#[test]
fn a_fifth_retained_root_is_refused() {
    let folders = scratch();
    let roots: Vec<PathBuf> = (0..5)
        .map(|at| folders.root.join("kept").join(format!("root-{at}")))
        .collect();
    for root in &roots {
        fs::create_dir_all(root).unwrap();
    }
    let mut sandbox = built(&folders, &folders.project);
    let mut accepted = Vec::new();
    for root in &roots {
        sandbox = sandbox.and_then(|kept| kept.guard_retained(root));
        if let Ok(kept) = &sandbox {
            assert!(kept.secret_paths().contains(root));
        }
        accepted.push(sandbox.is_ok());
    }
    assert_eq!(accepted, [true, true, true, true, false]);
    assert!(
        matches!(&sandbox, Err(SandboxError::Invalid(reason)) if reason == "too many retained roots"),
        "{:?}",
        sandbox.err()
    );
}

/// A retained root named by a relative path is refused before any disk read, even one that
/// names an existing folder from the working directory, on every platform.
#[test]
fn a_relative_retained_root_is_refused() {
    let folders = scratch();
    let relative = Path::new("src");
    assert!(relative.is_dir());
    let refused = retained(&folders, &folders.project, relative).err();
    assert!(
        matches!(&refused, Some(SandboxError::Invalid(reason)) if reason == "retained roots must be plain absolute paths"),
        "{refused:?}"
    );
}

/// A project root that sits inside a retained root is refused with the secret root line.
#[test]
fn a_project_root_inside_a_retained_root_is_refused() {
    let folders = scratch();
    let project = folders.retained.join("project");
    fs::create_dir_all(&project).unwrap();
    refused_as_secret(retained(&folders, &project, &folders.retained));
}

/// A retained root whose parent cannot be read is refused with the secret root line, never
/// kept by its path as a missing one is.
#[cfg(unix)]
#[test]
fn an_unreadable_retained_root_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let folders = scratch();
    fs::create_dir_all(&folders.retained).unwrap();
    fs::set_permissions(&folders.legacy, fs::Permissions::from_mode(0o000)).unwrap();
    let read = fs::metadata(&folders.retained).map_err(|error| error.kind());
    let result = retained(&folders, &folders.project, &folders.retained);
    fs::set_permissions(&folders.legacy, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(read.err(), Some(std::io::ErrorKind::PermissionDenied));
    refused_as_secret(result);
}
