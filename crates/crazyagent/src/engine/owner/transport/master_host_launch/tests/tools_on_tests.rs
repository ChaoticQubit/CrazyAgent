use super::*;

/// A tools-on master writes in its worktree and its own folders, nowhere else, and starts
/// the engine executable. On Linux the row first states the known v2.2.0 limit, a master
/// cannot add an entry at the top of its worktree, and then makes the worktree file
/// itself: the Linux boundary lets a master write the entries its worktree holds when a
/// command starts.
#[test]
fn a_tools_on_master_writes_only_in_its_worktree_and_own_folders_and_runs_the_engine() {
    use std::process::{Command, Stdio};
    let temporary = private_root();
    let base = owner_generation(&temporary);
    let root = Root::open(&base).unwrap();
    let repository = base.join("repository");
    let worktree = base.join("worktrees").join("lease");
    let home = base.join("profile-home");
    let install = base.join("install").join("bin");
    let engine_bin = base.join("engine").join("bin");
    let elsewhere = base.join("elsewhere");
    for directory in [
        &repository,
        &worktree,
        &home,
        &install,
        &engine_bin,
        &elsewhere,
    ] {
        private_directory(directory);
    }
    let script = |path: &Path, body: &str| {
        std::fs::write(
            path,
            format!("#!/bin/sh\n[ \"$1\" = first-exec ] && exit 3\n{body}"),
        )
        .unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let first = kernel_processes::spawn_gate::first_run(
            Command::new(path).arg("first-exec").current_dir(&base),
        );
        assert_eq!(first.code(), Some(3));
    };
    let executable = install.join("claude");
    script(&executable, "exit 0\n");
    let engine = engine_bin.join("crazyagent");
    script(
        &engine,
        "[ \"$1\" = team-mcp ] || exit 2\necho '{\"task\":\"probe\"}' >> \"$2\"\n",
    );
    let stray = elsewhere.join("tool");
    script(&stray, "exit 0\n");
    let main = repository.join("main.txt");
    std::fs::write(&main, "owner\n").unwrap();
    let (runtime_ref, capture_ref, capture) = allocate_master_capture(&root).unwrap();
    let sandbox = master_tools_sandbox(
        &root,
        &engine_of(&root),
        &runtime_ref,
        &repository,
        &worktree,
        &home,
        &executable,
        &ModelEndpoint::Native {},
        &engine,
        &AgentPolicy::default(),
        &[],
    )
    .unwrap();
    let turn = base.join(format!("master-runtime-{}", runtime_ref.as_str()));
    let tmp = turn.join(MASTER_TMP);
    let caches = default_master_tool_caches(root.engine_root().unwrap(), &repository);
    assert_eq!(
        sandbox
            .sandbox()
            .writable_roots()
            .map(PathBuf::as_path)
            .collect::<Vec<_>>(),
        [worktree.as_path(), home.as_path(), tmp.as_path()]
            .into_iter()
            .chain(caches.iter().map(PathBuf::as_path))
            .collect::<Vec<_>>()
    );
    let profile = sandbox.sandbox().profile();
    let owner = kernel_sandbox::toolchains::ToolHomes::owner()
        .unwrap()
        .home()
        .to_path_buf();
    for denied in [".claude", ".codex", "Library/Keychains"] {
        assert!(
            profile.contains(&format!("(subpath \"{}\")", owner.join(denied).display())),
            "{denied}"
        );
    }
    assert!(profile.contains("(global-name \"com.apple.SecurityServer\")"));
    assert!(profile.contains("(allow network-outbound (remote ip \"*:443\"))"));
    assert!(!profile.contains("(allow network*)"));
    let run = |program: &Path, args: &[&Path]| {
        let mut child = Command::new(program);
        child.args(args).current_dir(&worktree);
        let mut child = sandbox.wrap(&child).unwrap();
        child
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        kernel_processes::spawn_gate::status(&mut child)
            .unwrap()
            .success()
    };
    let write = |target: &Path| {
        run(
            Path::new("/bin/sh"),
            &[
                Path::new("-c"),
                Path::new("echo agent >> \"$1\""),
                Path::new("sh"),
                target,
            ],
        )
    };
    #[cfg(target_os = "linux")]
    {
        let fresh = worktree.join("fresh.txt");
        assert!(!write(&fresh), "{}", fresh.display());
        assert!(!fresh.exists());
        std::fs::write(worktree.join("work.txt"), "").unwrap();
    }
    for allowed in [
        worktree.join("work.txt"),
        home.join("account.txt"),
        tmp.join("scratch.txt"),
    ] {
        assert!(write(&allowed), "{}", allowed.display());
        assert_eq!(std::fs::read_to_string(&allowed).unwrap(), "agent\n");
    }
    for refused in [
        main.clone(),
        repository.join("new.txt"),
        base.join("escape.txt"),
        turn.join("escape.txt"),
        turn.join(format!("capture-{}.jsonl", capture_ref.as_str())),
        engine_bin.join("planted"),
    ] {
        assert!(!write(&refused), "{}", refused.display());
    }
    assert_eq!(std::fs::read_to_string(&main).unwrap(), "owner\n");
    assert!(!repository.join("new.txt").exists());
    assert_eq!(capture.metadata().unwrap().len(), 0);
    let drop = tmp.join(crate::team::tool::DROP_FILE);
    assert!(run(&engine, &[Path::new("team-mcp"), &drop]));
    assert_eq!(
        std::fs::read_to_string(&drop).unwrap(),
        "{\"task\":\"probe\"}\n"
    );
    assert!(!run(&stray, &[]));
}
