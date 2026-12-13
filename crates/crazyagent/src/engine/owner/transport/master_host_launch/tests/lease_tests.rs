use super::*;

/// V243-FIRMLINK-LAUNCH-ROOT (rv-sec2 19:24): a master turn of a project stored under the
/// data volume's long name builds its sandbox on the short name, while a worktree reached
/// through a link is still refused, never followed.
#[cfg(target_os = "macos")]
#[test]
fn a_master_turn_takes_the_long_name_of_its_folders_but_never_follows_a_link() {
    let long = |path: &Path| PathBuf::from(format!("/System/Volumes/Data{}", path.display()));
    let temporary = private_root();
    let base = owner_generation(&temporary);
    let root = Root::open(&base).unwrap();
    let repository = base.join("repository");
    let worktree = lease_worktree(&base);
    let home = base.join("profile-home");
    let install = base.join("install").join("bin");
    for directory in [&repository, &worktree, &home, &install] {
        private_directory(directory);
    }
    let linked = worktree.with_file_name("linked");
    std::os::unix::fs::symlink(&worktree, &linked).unwrap();
    let executable = install.join("codex");
    std::fs::write(&executable, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let build = |repository: &Path, worktree: &Path| {
        let (runtime_ref, _, _capture) = allocate_master_capture(&root).unwrap();
        master_sandbox(
            &root,
            &engine_of(&root),
            &runtime_ref,
            repository,
            worktree,
            &home,
            &executable,
            &ModelEndpoint::Native {},
            &AgentPolicy::default(),
            &[],
        )
        .is_ok()
    };
    assert!(long(&worktree).is_dir());
    assert!(
        build(&long(&repository), &long(&worktree)),
        "a long-named project must build its master sandbox"
    );
    assert!(
        !build(&repository, &linked),
        "a linked worktree must be refused, not followed"
    );
}

/// A master worktree in its owner generation, a place the engine never leases one, sits in
/// the engine folder outside `<engine>/worktrees`, so the master's sandbox is refused rather
/// than built, the guard naming the generation folder the worktree sits in.
#[test]
fn a_master_worktree_outside_the_engine_leases_folder_is_refused() {
    let temporary = private_root();
    let base = owner_generation(&temporary);
    let root = Root::open(&base).unwrap();
    let repository = base.join("repository");
    let worktree = base.join("worktrees").join("lease");
    let home = base.join("profile-home");
    let install = base.join("install").join("bin");
    let tmp = base.join("turn-tmp");
    for directory in [&repository, &worktree, &home, &install, &tmp] {
        private_directory(directory);
    }
    let executable = install.join("codex");
    std::fs::write(&executable, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (runtime_ref, _, _capture) = allocate_master_capture(&root).unwrap();
    let engine = engine_of(&root);
    let refused = master_sandbox(
        &root,
        &engine,
        &runtime_ref,
        &repository,
        &worktree,
        &home,
        &executable,
        &ModelEndpoint::Native {},
        &AgentPolicy::default(),
        &[],
    )
    .err()
    .map(|problem| problem.0);
    assert_eq!(refused.as_deref(), Some("master_sandbox_unavailable"));
    let direct = kernel_sandbox::profile::ProjectSandbox::new(
        &crate::sandbox::PROFILE_HOOKS,
        &worktree,
        &home,
        &tmp,
        kernel_sandbox::net::SandboxNetwork::Only(Vec::new()),
    )
    .and_then(|sandbox| sandbox.guard_engine_around(&engine, &base))
    .err();
    assert!(
        matches!(&direct, Some(kernel_sandbox::error::SandboxError::Invalid(line))
            if *line == kernel_sandbox::lines::project_in_engine_line(&base)),
        "{direct:?}"
    );
}
