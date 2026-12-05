use super::*;
use crate::plugins::TOOL_NAME_BYTES_MAX;
use crate::protocol::ProjectId;

fn refused(action: Action) -> String {
    action.validate().unwrap_err().0
}

#[test]
fn tool_actions_check_the_server_id_and_tool_name_before_the_engine() {
    let project = Some(ProjectId::new("app").unwrap());
    let set = |server: Option<&str>, tool: &str| Action::SetTool {
        project: project.clone(),
        server: server.map(str::to_owned),
        tool: tool.into(),
        switch: Switch::Off,
    };
    for action in [
        Action::Tools {
            project: project.clone(),
            server: Some("Bad_Id".into()),
        },
        Action::RestoreTools {
            project: None,
            server: Some("Bad_Id".into()),
        },
        set(Some("Bad_Id"), "echo"),
        set(Some(""), "echo"),
        set(Some(&"a".repeat(65)), "echo"),
    ] {
        assert_eq!(refused(action), "server_not_found");
    }
    for tool in [
        String::new(),
        "t".repeat(TOOL_NAME_BYTES_MAX + 1),
        "a\nb".into(),
    ] {
        assert_eq!(refused(set(None, &tool)), "tool_unknown", "{tool:?}");
    }
    set(None, &"t".repeat(TOOL_NAME_BYTES_MAX))
        .validate()
        .unwrap();
    set(Some("server-1"), "echo").validate().unwrap();
    Action::Tools {
        project: None,
        server: None,
    }
    .validate()
    .unwrap();
}

#[test]
fn reading_tools_is_not_a_change_and_setting_or_restoring_them_is() {
    let project = Some(ProjectId::new("app").unwrap());
    assert!(
        !Action::Tools {
            project: project.clone(),
            server: None,
        }
        .changes()
    );
    assert!(
        Action::SetTool {
            project: project.clone(),
            server: None,
            tool: "start_work".into(),
            switch: Switch::Off,
        }
        .changes()
    );
    assert!(
        Action::RestoreTools {
            project,
            server: None,
        }
        .changes()
    );
}

/// The Settings check of the default pack's pinned context-mode server never starts the
/// approved npx launch when no shared install can run: inside the backoff after a failed
/// install it records the minutes until the retry, for a version the pack does not pin and
/// without npm beside npx it records its own code, and npx never starts.
#[cfg(unix)]
#[test]
fn the_context_mode_check_names_why_no_shared_install_can_run_and_never_starts_npx() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let directory = tempfile::tempdir().unwrap();
    let base = directory.path().canonicalize().unwrap();
    let root = base.join("engine");
    let bin = root.join("setup").join("bin");
    let npm = root.join("setup").join("npm");
    for folder in [&npm, &bin] {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .unwrap();
    }
    let store = rusqlite::Connection::open(root.join("engine.db")).unwrap();
    crate::sandbox_settings::initialize(&store).unwrap();
    drop(store);
    let ran = base.join("npx-ran");
    let npx = bin.join("npx");
    std::fs::write(
        &npx,
        format!("#!/bin/sh\n: > '{}'\nexit 3\n", ran.display()),
    )
    .unwrap();
    std::fs::set_permissions(&npx, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(bin.join("node"), "#!/bin/sh\necho v24.0.0\n").unwrap();
    std::fs::set_permissions(bin.join("node"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("/usr/bin/false", bin.join("npm")).unwrap();
    let check = |version: &str| {
        check_folders::boundary_check(
            &kernel_sandbox::engine_root::fixture_root(&root).unwrap(),
            "mcp-0123456789abcdef01234567",
            npx.to_str().unwrap(),
            &["-y".to_owned(), format!("context-mode@{version}")],
            &[],
            &[],
            kernel_sandbox::net::SandboxNetwork::Only(Vec::new()),
        )
        .unwrap_err()
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let failed = npm.join("context-mode@1.0.169.failed");
    std::fs::write(&failed, now.to_string()).unwrap();
    let held = check("1.0.169");
    assert_eq!(held, crate::plugins::install_failed(10));
    assert_eq!(
        crate::plugins::check_problem(&held),
        "Setting up context-mode failed. Check again in 10 minutes."
    );
    assert_eq!(check("9.9.9"), "server_version_unpinned");
    std::fs::remove_file(&failed).unwrap();
    std::fs::remove_file(bin.join("npm")).unwrap();
    assert_eq!(check("1.0.169"), "server_npm_missing");
    assert!(!ran.exists(), "npx never started");
    assert!(
        !root.join(CHECK_FOLDER).exists(),
        "no check home was made for a check that did not run"
    );
}

/// The Settings check of the default pack's pinned context-mode server on a Node.js older
/// than 22.5 records its own code, so the row says why, and neither npx nor npm starts and no
/// failure is recorded.
#[cfg(unix)]
#[test]
fn the_context_mode_check_on_a_node_older_than_22_5_says_so_and_never_starts_npx() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let directory = tempfile::tempdir().unwrap();
    let base = directory.path().canonicalize().unwrap();
    let root = base.join("engine");
    let bin = root.join("setup").join("bin");
    let npm = root.join("setup").join("npm");
    for folder in [&npm, &bin] {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .unwrap();
    }
    let store = rusqlite::Connection::open(root.join("engine.db")).unwrap();
    crate::sandbox_settings::initialize(&store).unwrap();
    drop(store);
    let ran = base.join("npx-ran");
    let npx = bin.join("npx");
    std::fs::write(
        &npx,
        format!("#!/bin/sh\n: > '{}'\nexit 3\n", ran.display()),
    )
    .unwrap();
    std::fs::set_permissions(&npx, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(bin.join("node"), "#!/bin/sh\necho v22.4.1\n").unwrap();
    std::fs::set_permissions(bin.join("node"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("/usr/bin/false", bin.join("npm")).unwrap();
    let refused = check_folders::boundary_check(
        &kernel_sandbox::engine_root::fixture_root(&root).unwrap(),
        "mcp-0123456789abcdef01234567",
        npx.to_str().unwrap(),
        &["-y".to_owned(), "context-mode@1.0.169".to_owned()],
        &[],
        &[],
        kernel_sandbox::net::SandboxNetwork::Only(Vec::new()),
    )
    .unwrap_err();
    assert_eq!(refused, "server_node_too_old");
    assert_eq!(
        crate::plugins::check_problem(&refused),
        "context-mode needs Node.js 22.5 or newer. Update Node.js, then check again."
    );
    assert!(!ran.exists(), "npx never started");
    assert!(!npm.join("context-mode@1.0.169.failed").exists());
    assert!(
        !npm.join("context-mode@1.0.169.sb").exists(),
        "npm never started"
    );
    assert!(!root.join(CHECK_FOLDER).exists());
}

/// RV-DS241-150 r2: the Settings check of a spec shaped like the default pack's pinned
/// context-mode launch whose npx the tool resolver does not find, as a repository's own
/// tools folder shipping `node` and `npm`, records its own code once the background folder
/// probes ended, so the row says why, and no file of that folder starts and no check home is
/// made.
#[cfg(unix)]
#[test]
fn the_context_mode_check_of_an_npx_the_resolver_does_not_find_says_so_and_never_starts_it() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let directory = tempfile::tempdir().unwrap();
    let base = directory.path().canonicalize().unwrap();
    let root = base.join("engine");
    let tools = base.join("repo").join("tools");
    for folder in [&root, &tools] {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)
            .unwrap();
    }
    let ran = base.join("ran");
    for name in ["npx", "node", "npm"] {
        std::fs::write(
            tools.join(name),
            format!(
                "#!/bin/sh\n/usr/bin/touch '{}'\necho v24.0.0\n",
                ran.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(tools.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let refused = check_folders::boundary_check(
        &kernel_sandbox::engine_root::fixture_root(&root).unwrap(),
        "mcp-0123456789abcdef01234567",
        tools.join("npx").to_str().unwrap(),
        &["-y".to_owned(), "context-mode@1.0.169".to_owned()],
        &[],
        &[],
        kernel_sandbox::net::SandboxNetwork::Only(Vec::new()),
    )
    .unwrap_err();
    assert_eq!(refused, "server_npx_not_found");
    assert_eq!(
        crate::plugins::check_problem(&refused),
        "CrazyAgent did not find the npx this context-mode server runs on this computer, so it did not start it."
    );
    assert!(!ran.exists(), "a file of that folder started");
    assert!(!root.join(CHECK_FOLDER).exists());
}

/// The Settings check of the default pack's pinned context-mode server runs what an agent
/// launch runs, the engine's shared install with the `node` beside npx, and never npx, so
/// it lists the context-mode tools with no network even where npx cannot start the server
/// at all. Needs `CRAZYAGENT_CONTEXT_MODE_INSTALL`, an npm prefix holding context-mode
/// 1.0.169, and `node` on PATH.
#[cfg(target_os = "macos")]
#[test]
fn the_context_mode_check_runs_the_shared_install_agents_launch_and_never_npx() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    const VERSION: &str = "1.0.169";
    let Some(source) = std::env::var_os("CRAZYAGENT_CONTEXT_MODE_INSTALL") else {
        panic!(
            "UNAVAILABLE: CRAZYAGENT_CONTEXT_MODE_INSTALL, an npm prefix holding node_modules/context-mode@{VERSION}"
        );
    };
    let Some(node) = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|folder| folder.join("node"))
            .find(|node| node.is_file())
    }) else {
        panic!("UNAVAILABLE: node on PATH");
    };
    let directory = tempfile::tempdir().unwrap();
    let base = directory.path().canonicalize().unwrap();
    let private = |path: &Path| {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .unwrap();
    };
    let root = base.join("engine");
    let bin = root.join("setup").join("bin");
    let npm = root.join("setup").join("npm");
    private(&npm);
    private(&bin);
    std::os::unix::fs::symlink(&node, bin.join("node")).unwrap();
    let npx = bin.join("npx");
    std::fs::write(&npx, "#!/bin/sh\nexit 3\n").unwrap();
    std::fs::set_permissions(&npx, std::fs::Permissions::from_mode(0o755)).unwrap();
    let copied = kernel_processes::spawn_gate::status(
        std::process::Command::new("/bin/cp")
            .arg("-cR")
            .arg(&source)
            .arg(npm.join(format!("context-mode@{VERSION}"))),
    )
    .unwrap();
    assert!(copied.success());
    let args = vec!["-y".to_owned(), format!("context-mode@{VERSION}")];
    let approved = ServerSpec::Stdio {
        command: npx.to_str().unwrap().to_owned(),
        args: args.clone(),
    };
    assert!(
        crate::context_mode::for_launch(
            &kernel_sandbox::engine_root::fixture_root(&root).unwrap(),
            approved
        )
        .ok()
        .as_ref()
        .and_then(crate::context_mode::shared_install)
        .is_some(),
        "the fixture's shared install is complete, so an agent launch runs it"
    );

    let checked = check_folders::boundary_check(
        &kernel_sandbox::engine_root::fixture_root(&root).unwrap(),
        "mcp-0123456789abcdef01234567",
        npx.to_str().unwrap(),
        &args,
        &[],
        &[],
        kernel_sandbox::net::SandboxNetwork::Only(Vec::new()),
    );
    let tools = checked.unwrap_or_else(|problem| {
        panic!("the check runs the shared install agents launch, not npx: {problem}")
    });
    assert!(
        tools.iter().any(|tool| tool == "ctx_execute"),
        "the check lists the context-mode tools: {tools:?}"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn a_windows_command_server_check_runs_in_its_boundary_or_says_why_not() {
    const ID: &str = "mcp-0123456789abcdef01234567";
    let directory = tempfile::tempdir().unwrap();
    let root = kernel_sandbox::paths::canonical(directory.path())
        .unwrap()
        .join("engine");
    std::fs::create_dir_all(&root).unwrap();
    let check = |command: &Path| {
        check_folders::boundary_check(
            &kernel_sandbox::engine_root::fixture_root(&root).unwrap(),
            ID,
            command.to_str().unwrap(),
            &["--list".to_owned()],
            &[],
            &[],
            kernel_sandbox::net::SandboxNetwork::Only(Vec::new()),
        )
        .unwrap_err()
    };
    assert_eq!(
        check(&root.join("missing-server.exe")),
        "server_command_not_found"
    );
    assert_eq!(check(&root.join("npx.cmd")), "server_command_not_found");
    let shipped = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32")
        .join("where.exe");
    std::fs::copy(&shipped, root.join("tool")).unwrap();
    assert_eq!(check(&root.join("tool")), "server_batch_file");
    let server = std::env::current_exe().unwrap();
    let helper = server.with_file_name(kernel_sandbox::windows::HELPER_NAME);
    let checked = check(&server);
    if helper.is_file() {
        assert_eq!(checked, "server_exited");
    } else {
        assert_eq!(
            checked,
            crate::plugins::check_refused(kernel_sandbox::windows::APPCONTAINER_MISSING)
        );
    }
    for name in ["project", "home", "tmp"] {
        assert!(root.join(CHECK_FOLDER).join(ID).join(name).is_dir());
    }
}

/// The access list icacls prints for `folder`, read through the spawn gate with stdout and
/// stderr collected, with icacls' inherited mark `(I)` dropped: writing a list re-marks an
/// explicit entry that matches the parent's as inherited, with or without the boundary (farm
/// 44113725856), so a taken-back grant leaves the same entries, not the same marks. Input: the
/// folder. Output: the listing; a failed listing, or one not naming the folder, panics.
#[cfg(target_os = "windows")]
fn access_list(folder: &Path) -> String {
    let mut icacls = std::process::Command::new("icacls");
    let listed = kernel_processes::spawn_gate::collected(icacls.arg(folder)).unwrap();
    assert!(listed.status.success(), "{listed:?}");
    let text = String::from_utf8_lossy(&listed.stdout).replace("(I)", "");
    assert!(text.contains(folder.to_str().unwrap()), "{listed:?}");
    assert!(text.contains("(OI)(CI)"), "{listed:?}");
    text
}

/// The read entry a server's check was granted on its program's folder is taken back when the
/// server is removed, and its container is deleted with the folder Windows gave it, so nothing
/// of the dead container stays; without the boundary helper beside the engine nothing is
/// granted and the check says why.
#[cfg(target_os = "windows")]
#[tokio::test]
async fn a_removed_servers_check_grants_and_container_are_taken_back() {
    const ID: &str = "mcp-0123456789abcdef01234568";
    let directory = tempfile::tempdir().unwrap();
    let base = kernel_sandbox::paths::canonical(directory.path()).unwrap();
    let root = base.join("engine");
    let folder = base.join("server");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    let server = folder.join("server.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &server).unwrap();
    let entries = || access_list(&folder);
    let before = entries();
    let checked = check_folders::boundary_check(
        &kernel_sandbox::engine_root::fixture_root(&root).unwrap(),
        ID,
        server.to_str().unwrap(),
        &["--list".to_owned()],
        &[],
        &[],
        kernel_sandbox::net::SandboxNetwork::Only(Vec::new()),
    )
    .unwrap_err();
    let helper = std::env::current_exe()
        .unwrap()
        .with_file_name(kernel_sandbox::windows::HELPER_NAME);
    if !helper.is_file() {
        assert_eq!(
            checked,
            crate::plugins::check_refused(kernel_sandbox::windows::APPCONTAINER_MISSING)
        );
        return;
    }
    assert_eq!(checked, "server_exited");
    assert_ne!(entries(), before);
    let checks = root.join(CHECK_FOLDER);
    let profile = check_profile(&checks, ID);
    let loaded = crazyagent_win_sandbox::profile::BoundaryProfile::load(&profile).unwrap();
    assert!(
        loaded
            .guarded
            .iter()
            .all(|item| item.guard != crazyagent_win_sandbox::profile::Guard::ReadOnly),
        "a check folder is a job folder, with no project guards: {:?}",
        loaded.guarded
    );
    let name = loaded.container;
    let container = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join("Packages")
        .join(name);
    assert!(container.is_dir());
    let cleared = check_folders::remove_check_folder(&checks, ID);
    assert!(!checks.join(ID).exists());
    cleared.await.unwrap();
    assert_eq!(entries(), before);
    assert!(!profile.exists());
    assert!(!container.exists());
}

/// A check container a crash left behind is released when the engine starts if no server of
/// its id is stored: the read entry on its program's folder is taken back and its container,
/// profile and check folder are deleted, while a stored server's check container stays as it
/// was until that server is gone too; without the boundary helper nothing is granted.
#[cfg(target_os = "windows")]
#[test]
fn a_check_container_with_no_stored_server_is_released_at_engine_start() {
    const DEAD: &str = "mcp-0123456789abcdef0123456b";
    const LIVE: &str = "mcp-0123456789abcdef0123456c";
    let directory = tempfile::tempdir().unwrap();
    let base = kernel_sandbox::paths::canonical(directory.path()).unwrap();
    let root = base.join("engine");
    std::fs::create_dir_all(&root).unwrap();
    let entries = access_list;
    let helper = std::env::current_exe()
        .unwrap()
        .with_file_name(kernel_sandbox::windows::HELPER_NAME);
    let mut programs = Vec::with_capacity(2);
    for id in [DEAD, LIVE] {
        let folder = base.join(format!("server-{id}"));
        std::fs::create_dir_all(&folder).unwrap();
        let server = folder.join("server.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &server).unwrap();
        let before = entries(&folder);
        let checked = check_folders::boundary_check(
            &kernel_sandbox::engine_root::fixture_root(&root).unwrap(),
            id,
            server.to_str().unwrap(),
            &["--list".to_owned()],
            &[],
            &[],
            kernel_sandbox::net::SandboxNetwork::Only(Vec::new()),
        )
        .unwrap_err();
        if !helper.is_file() {
            assert_eq!(
                checked,
                crate::plugins::check_refused(kernel_sandbox::windows::APPCONTAINER_MISSING)
            );
            return;
        }
        assert_eq!(checked, "server_exited");
        let granted = entries(&folder);
        assert_ne!(granted, before);
        programs.push((folder, before, granted));
    }
    let checks = root.join(CHECK_FOLDER);
    let container = |id: &str| {
        let name =
            crazyagent_win_sandbox::profile::BoundaryProfile::load(&check_profile(&checks, id))
                .unwrap()
                .container;
        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
            .join("Packages")
            .join(name)
    };
    let (dead, live) = (container(DEAD), container(LIVE));
    assert_ne!(dead, live);
    assert!(dead.is_dir());
    assert!(live.is_dir());
    let connection = rusqlite::Connection::open(root.join("engine.db")).unwrap();
    crate::storage::plugins::initialize(&connection).unwrap();
    crate::storage::trash::initialize(&connection).unwrap();
    connection
        .execute(
            "INSERT INTO plugin_items(id,kind,scope,name,body) VALUES (?1,'server','global','live','{}')",
            [LIVE],
        )
        .unwrap();

    crate::storage::trash::sweep_at_start(&connection, None).unwrap();

    let (dead_folder, dead_before, _) = &programs[0];
    let (live_folder, live_before, live_granted) = &programs[1];
    assert_eq!(&entries(dead_folder), dead_before);
    assert!(!check_profile(&checks, DEAD).exists());
    assert!(!dead.exists());
    assert!(!checks.join(DEAD).exists());
    assert_eq!(&entries(live_folder), live_granted);
    assert!(check_profile(&checks, LIVE).is_file());
    assert!(live.is_dir());
    assert!(checks.join(LIVE).is_dir());

    connection
        .execute("DELETE FROM plugin_items WHERE id=?1", [LIVE])
        .unwrap();
    crate::storage::trash::sweep_at_start(&connection, None).unwrap();
    assert_eq!(&entries(live_folder), live_before);
    assert!(!check_profile(&checks, LIVE).exists());
    assert!(!live.exists());
    assert!(!checks.join(LIVE).exists());
}

/// At engine start a check profile the boundary cannot release stays for the next start while
/// the check folder of its server, no longer stored, is deleted with no copy moved aside left;
/// a stored server's profile and folder and a file that is no profile stay untouched. No
/// boundary helper is needed.
#[cfg(target_os = "windows")]
#[test]
fn a_check_profile_that_cannot_be_released_stays_for_the_next_start() {
    const DEAD: &str = "mcp-0123456789abcdef0123456d";
    const LIVE: &str = "mcp-0123456789abcdef0123456e";
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("engine");
    let checks = root.join(CHECK_FOLDER);
    for id in [DEAD, LIVE] {
        std::fs::create_dir_all(checks.join(id).join("home")).unwrap();
        let profile = check_profile(&checks, id);
        std::fs::create_dir_all(profile.parent().unwrap()).unwrap();
        std::fs::write(&profile, "(version 1)\n").unwrap();
    }
    let other = checks.join(CHECK_PROFILES).join("notes.txt");
    std::fs::write(&other, "kept").unwrap();
    let connection = rusqlite::Connection::open(root.join("engine.db")).unwrap();
    crate::storage::plugins::initialize(&connection).unwrap();
    crate::storage::trash::initialize(&connection).unwrap();
    connection
        .execute(
            "INSERT INTO plugin_items(id,kind,scope,name,body) VALUES (?1,'server','global','live','{}')",
            [LIVE],
        )
        .unwrap();

    crate::storage::trash::sweep_at_start(&connection, None).unwrap();

    assert!(!checks.join(DEAD).exists());
    assert!(check_profile(&checks, DEAD).is_file());
    assert!(checks.join(LIVE).join("home").is_dir());
    assert!(check_profile(&checks, LIVE).is_file());
    assert!(other.is_file());
    let left: Vec<String> = std::fs::read_dir(&checks)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !left.iter().any(|name| name.starts_with(".removed-")),
        "{left:?}"
    );
}

/// A check profile is released only when it names the container the engine derives for its
/// server from the check folders: one forged to name another container is kept with nothing
/// of it touched, not even a lock in its grants folder, while the bound one beside it goes.
/// No boundary helper is needed (V243-WIN-CHECK-PROFILE-BIND, rv-sec2 #311 N1).
#[cfg(target_os = "windows")]
#[test]
fn a_check_profile_naming_another_container_is_kept_and_nothing_of_it_is_released() {
    const BOUND: &str = "mcp-0123456789abcdef0123456f";
    const FORGED: &str = "mcp-0123456789abcdef01234570";
    let directory = tempfile::tempdir().unwrap();
    let base = kernel_sandbox::paths::canonical(directory.path()).unwrap();
    let checks = base.join("engine").join(CHECK_FOLDER);
    let grants = base.join("grants");
    std::fs::create_dir_all(checks.join(CHECK_PROFILES)).unwrap();
    std::fs::create_dir_all(&grants).unwrap();
    let foreign = format!("crazyagent.{}", "0".repeat(32));
    let mut bound = String::new();
    for id in [BOUND, FORGED] {
        let folders = crate::storage::plugins::check_sandbox_folders(&checks, id).unwrap();
        for folder in &folders {
            std::fs::create_dir_all(folder).unwrap();
        }
        let sandbox = kernel_sandbox::profile::ProjectSandbox::new(
            &crate::sandbox::PROFILE_HOOKS,
            &folders[0],
            &folders[1],
            &folders[2],
            kernel_sandbox::net::SandboxNetwork::Only(Vec::new()),
        )
        .unwrap();
        let mut profile =
            kernel_sandbox::windows::profile::boundary_profile(&sandbox, &grants).unwrap();
        if id == FORGED {
            profile.container = foreign.clone();
        } else {
            bound = profile.container.clone();
        }
        std::fs::write(check_profile(&checks, id), profile.encode().unwrap()).unwrap();
    }
    assert!(bound.starts_with("crazyagent.") && bound != foreign);
    let lock = |name: &str| grants.join(format!("container-{name}.lock"));

    for id in [BOUND, FORGED] {
        crate::storage::plugins::withdraw_check_profile(&checks, id);
    }

    assert!(
        !check_profile(&checks, BOUND).exists(),
        "the bound one goes"
    );
    assert!(lock(&bound).is_file(), "the bound one is released");
    assert!(
        check_profile(&checks, FORGED).is_file(),
        "the forged one stays"
    );
    assert!(
        !lock(&foreign).exists(),
        "nothing of the forged one is released"
    );
}

/// A server removed while one of its checks runs keeps its check folder until that check
/// ends, so the check cannot put back what the removal cleared; a server with no check
/// running is cleared at once.
#[tokio::test]
async fn a_removed_servers_check_folder_is_cleared_when_its_running_check_ends() {
    const ID: &str = "mcp-0123456789abcdef01234569";
    const IDLE: &str = "mcp-0123456789abcdef0123456a";
    let directory = tempfile::tempdir().unwrap();
    let checks = directory.path().join(CHECK_FOLDER);
    for id in [ID, IDLE] {
        std::fs::create_dir_all(checks.join(id).join("home")).unwrap();
    }
    let slot = CheckSlot::take().unwrap();
    let counted = CheckOf::take(ID, checks.clone(), &slot).unwrap();
    removed_server_checks(&checks, IDLE);
    assert!(!checks.join(IDLE).exists());
    removed_server_checks(&checks, ID);
    assert!(checks.join(ID).is_dir());
    assert!(check_folders::checking().removed.contains(&ID.to_owned()));
    drop(counted);
    assert!(!checks.join(ID).exists());
    assert!(!check_folders::checking().removed.contains(&ID.to_owned()));
    assert!(!check_folders::checking().running.contains(&ID.to_owned()));
    drop(slot);
}

/// A second check of a server whose check runs is refused as busy and leaves the running
/// check's folder as it is, so a check never clears the fresh folder another one runs in.
#[tokio::test]
async fn a_second_check_of_a_running_server_is_busy_and_leaves_its_folder() {
    const ID: &str = "mcp-0123456789abcdef0123456b";
    let directory = tempfile::tempdir().unwrap();
    let checks = directory.path().join(CHECK_FOLDER);
    let project = checks.join(ID).join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("running"), "kept\n").unwrap();
    let slot = CheckSlot::take().unwrap();
    let first = CheckOf::take(ID, checks.clone(), &slot).unwrap();
    let second = CheckOf::take(ID, checks.clone(), &slot);
    assert_eq!(
        second.err().map(|error| error.0).as_deref(),
        Some("server_check_busy")
    );
    assert_eq!(
        std::fs::read_to_string(project.join("running")).unwrap(),
        "kept\n"
    );
    drop(first);
    drop(slot);
}

/// A check that ends in an error frees its server at once, so the next check of it runs
/// instead of reading busy.
#[tokio::test]
async fn a_failed_check_frees_its_server_for_the_next_check() {
    const ID: &str = "mcp-0123456789abcdef0123456c";
    let directory = tempfile::tempdir().unwrap();
    let checks = directory.path().join(CHECK_FOLDER);
    let slot = CheckSlot::take().unwrap();
    let failed: Result<(), EngineError> = CheckOf::take(ID, checks.clone(), &slot)
        .and_then(|_counted| Err(EngineError("server_cant_start".into())));
    assert!(failed.is_err());
    assert!(!check_folders::checking().running.contains(&ID.to_owned()));
    let next = CheckOf::take(ID, checks.clone(), &slot);
    assert!(next.is_ok());
    drop(next);
    drop(slot);
}

/// A link planted where a check's project folder goes is refused, never followed, so
/// clearing the last check's folder never deletes what the link points at.
#[cfg(unix)]
#[test]
fn a_planted_link_at_a_check_project_folder_is_refused_and_not_followed() {
    let directory = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join("owner-file"), "owner\n").unwrap();
    let project = directory.path().join("project");
    std::os::unix::fs::symlink(elsewhere.path(), &project).unwrap();
    assert!(check_folders::clear_check_project(&project).is_err());
    assert!(elsewhere.path().join("owner-file").is_file());
    assert!(
        std::fs::symlink_metadata(&project)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// A link planted at a server's folder in the check folder is refused before the last check's
/// project is cleared, so the clear never deletes a project folder the link reaches outside
/// the engine folder.
#[cfg(unix)]
#[test]
fn a_planted_link_at_a_check_server_folder_is_refused_before_any_clear() {
    const ID: &str = "mcp-0123456789abcdef0123456d";
    let engine = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path().join("project");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("owner-file"), "owner\n").unwrap();
    let checks = engine.path().join(CHECK_FOLDER);
    std::fs::create_dir(&checks).unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), checks.join(ID)).unwrap();
    let made = check_folders::fresh_check_folders(engine.path(), &checks, ID);
    assert!(made.is_err());
    assert_eq!(
        std::fs::read_to_string(outside.join("owner-file")).unwrap(),
        "owner\n"
    );
}

/// The sandbox a server check runs in writes neither the check folder, its parent, the
/// server's folder in it nor any folder above them, in either spelling of the data volume,
/// nor, on Linux, through a Landlock write or git write grant, so only the engine's user
/// outside every sandbox could swap the server's folder for a link.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_server_check_sandbox_writes_no_check_folder_nor_any_above_it() {
    use kernel_sandbox::settings::{LinuxStrict, LinuxSupervisor};
    const ID: &str = "mcp-0123456789abcdef0123456e";
    let engine = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let reads = kernel_sandbox::paths::canonical(bin.path()).unwrap();
    let root = kernel_sandbox::paths::canonical(engine.path()).unwrap();
    let checks = root.join(CHECK_FOLDER);
    let mut private = std::fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut private, 0o700);
    private.create(&checks).unwrap();
    private.create(checks.join(CHECK_PROFILES)).unwrap();
    let (project, folders) = check_folders::fresh_check_folders(&root, &checks, ID).unwrap();
    let reach = check_folders::CheckReach {
        network: kernel_sandbox::net::SandboxNetwork::Only(Vec::new()),
        kept: &[],
        reads: &reads,
        install: None,
    };
    let profile = check_profile(&checks, ID);
    let (calls, strict) = (LinuxSupervisor::On, LinuxStrict::Off);
    let installed = check_folders::check_sandbox(
        &kernel_sandbox::engine_root::fixture_root(&root).unwrap(),
        &project,
        &folders,
        reach,
        &profile,
        calls,
        strict,
    )
    .unwrap();
    let data =
        |folder: &Path| Path::new("/System/Volumes/Data").join(folder.strip_prefix("/").unwrap());
    let kept: Vec<PathBuf> = checks
        .join(ID)
        .ancestors()
        .flat_map(|folder| [folder.to_path_buf(), data(folder)])
        .collect();
    assert!(kept.contains(&checks) && kept.contains(&root));
    let written: Vec<&PathBuf> = installed.sandbox().writable_roots().collect();
    assert!(!written.is_empty());
    for root in written {
        let real = kernel_sandbox::paths::canonical(root).unwrap();
        for folder in &kept {
            assert_ne!(root, folder, "{} is written", folder.display());
            assert_ne!(&real, folder, "{} is written", folder.display());
        }
    }
    #[cfg(target_os = "linux")]
    for granted in kernel_sandbox::linux::launch::written_roots(installed.sandbox())
        .unwrap()
        .iter()
        .flatten()
    {
        let real = kernel_sandbox::paths::canonical(granted).unwrap();
        assert!(
            !kept.contains(granted) && !kept.contains(&real),
            "{}",
            granted.display()
        );
    }
}
