use super::{LaunchPaths, PolicyCaps, launch_paths};
use crate::layout::{HostLayout, LayoutScope, agent_sandbox};
use crate::sdk_storage::{HostLog, StorageCaps};
use kernel_common::names::ENGINE_DATABASE;
use kernel_sandbox::error::SandboxError;
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::policy::{AgentAccess, AgentNetwork};
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::toolchains::ToolHomes;
use kernel_storage::namespace;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::project_policy::Provide;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

const PROJECT: &str = "process-1";

struct Folders {
    _temp: tempfile::TempDir,
    root: PathBuf,
    layout: HostLayout,
    project: PathBuf,
}

fn git(project: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(project)
        .env("GIT_AUTHOR_NAME", "row")
        .env("GIT_AUTHOR_EMAIL", "row@localhost")
        .env("GIT_COMMITTER_NAME", "row")
        .env("GIT_COMMITTER_EMAIL", "row@localhost")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

fn folders() -> Folders {
    let temp = tempfile::tempdir().unwrap();
    let root = kernel_sandbox::paths::canonical(temp.path()).unwrap();
    let base: OsString = root.join("base").into_os_string();
    let name = if cfg!(windows) {
        "LOCALAPPDATA"
    } else {
        "HOME"
    };
    let legacy = root.join("legacy");
    fs::create_dir(&legacy).unwrap();
    fs::write(legacy.join(ENGINE_DATABASE), "held").unwrap();
    let layout = HostLayout::from_env(|asked| match asked {
        "CRAZYAGENT_HOME" => Some(legacy.clone().into_os_string()),
        _ => (asked == name).then(|| base.clone()),
    })
    .unwrap();
    layout.prepare().unwrap();
    crate::store::open(layout.state_root()).unwrap();
    fs::create_dir_all(layout.agents().join("run/home")).unwrap();
    fs::create_dir_all(layout.agents().join("run/tmp")).unwrap();
    let project = root.join("work").join("project");
    fs::create_dir_all(project.join("secret")).unwrap();
    git(&project, &["init", "-q"]);
    git(&project, &["commit", "-q", "--allow-empty", "-m", "start"]);
    git(
        &project,
        &["worktree", "add", "-q", ".crazyagent/worktrees/w"],
    );
    Folders {
        _temp: temp,
        root,
        layout,
        project,
    }
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

fn with_policies<T>(
    state_root: &Path,
    run: impl FnOnce(&PolicyCaps<'_>, &StorageCaps<'_, '_, '_>) -> T,
) -> T {
    let temp = tempfile::tempdir().unwrap();
    let mut db = Connection::open(temp.path().join(ENGINE_DATABASE)).unwrap();
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
         INSERT INTO state VALUES (1, 0);
         CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);",
    )
    .unwrap();
    namespace::initialize(&db).unwrap();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, Box::new(|_| Ok(())), |revision| {
        Ok(format!(
            r#"{{"cursor":{revision},"request_id":"r{revision}","client_id":"row"}}"#
        ))
    });
    let storage = StorageCaps::new(&log, 7);
    run(
        &PolicyCaps {
            storage: &storage,
            state_root,
            home: None,
        },
        &storage,
    )
}

fn build(folders: &Folders, paths: &LaunchPaths) -> Result<InstalledSandbox, SandboxError> {
    let _scope = LayoutScope::enter(&folders.layout);
    let run = folders.layout.agents().join("run");
    let profile = folders.layout.profiles().join("agent.sb");
    fs::write(&profile, "").unwrap();
    agent_sandbox(
        &folders.layout,
        &folders.project,
        &folders.project.join(".crazyagent/worktrees/w"),
        &run.join("home"),
        &run.join("tmp"),
        SandboxNetwork::Open,
        &profile,
        paths,
    )
}

fn invalid_code(result: Result<InstalledSandbox, SandboxError>) -> String {
    match result {
        Err(SandboxError::Invalid(code)) => code,
        other => panic!("{:?}", other.map(drop)),
    }
}

#[test]
fn a_save_is_checked_versioned_and_read_back() {
    let folders = folders();
    let secret = text(&folders.project.join("secret"));
    with_policies(folders.layout.state_root(), |policies, storage| {
        let save = |policy: Option<&str>, reads: &[&str], hidden: &[&str], version| {
            policies.save(
                "project-ui",
                PROJECT.to_owned(),
                policy.map(str::to_owned),
                reads.iter().map(|path| (*path).to_owned()).collect(),
                hidden.iter().map(|path| (*path).to_owned()).collect(),
                version,
            )
        };
        let code = |result: Result<u64, Refusal>| match result {
            Err(Refusal::Rejected { code }) => code,
            other => panic!("{other:?}"),
        };
        assert_eq!(code(save(Some("{}"), &[], &[], 0)), "agent_policy_invalid");
        assert_eq!(
            code(save(None, &["relative"], &[], 0)),
            "read_path_not_absolute"
        );
        assert_eq!(
            code(save(None, &[], &["secret"], 0)),
            "hidden_path_not_absolute"
        );
        let state = text(folders.layout.state_root());
        assert!(
            save(None, &[&state], &[], 0).is_err(),
            "the state root stays closed"
        );
        assert_eq!(save(None, &[], &[&secret, &secret], 0), Ok(1));
        assert_eq!(code(save(None, &[], &[], 0)), "stale_revision");
        let stored = policies.get("project-ui", PROJECT.to_owned()).unwrap();
        assert_eq!(
            (stored.hidden_paths, stored.version),
            (vec![secret.clone()], 1)
        );
        assert_eq!(
            launch_paths(storage, PROJECT).unwrap().hidden,
            std::slice::from_ref(&secret)
        );
        assert!(!kernel_plugin_host::manifest::is_plugin_id(super::OWNER));
    });
}

#[cfg(target_os = "macos")]
#[test]
fn a_hidden_folder_is_closed_in_the_installed_profile_even_inside_a_read_folder() {
    let folders = folders();
    let secret = folders.project.join("secret");
    fs::write(secret.join("key"), "held").unwrap();
    fs::write(folders.project.join("open"), "seen").unwrap();
    let rule = format!("(subpath \"{}\")", secret.display());
    let denies = "(deny file-read* file-write* process-exec file-link file-clone";

    let open = build(&folders, &LaunchPaths::default()).unwrap();
    let plain = fs::read_to_string(open.profile()).unwrap();
    assert!(!plain.contains(&text(&secret)));
    drop(open);

    let work = folders.root.join("work");
    let legacy = folders.root.join("legacy");
    let docs = folders.root.join("docs");
    fs::create_dir(&docs).unwrap();
    fs::write(docs.join("note"), "seen").unwrap();
    assert!(!plain.contains(&text(&docs)));
    let paths = LaunchPaths {
        policy: Default::default(),
        reads: vec![text(&work), text(&docs), text(&legacy)],
        hidden: vec![text(&secret)],
    };
    let installed = build(&folders, &paths).unwrap();
    let profile = fs::read_to_string(installed.profile()).unwrap();
    profile
        .find(&format!("{denies}\n  {rule}"))
        .expect("a deny rule");
    assert_eq!(profile.matches(&rule).count(), 1, "no allow rule names it");
    assert!(profile.contains(&text(&docs)), "a read folder is granted");
    assert!(
        profile.contains(&format!("(subpath \"{}\")", work.display())),
        "the folder that covers the hidden one is granted"
    );
    let cat = |path: &Path| {
        std::process::Command::new("/usr/bin/sandbox-exec")
            .arg("-f")
            .arg(installed.profile())
            .arg("/bin/cat")
            .arg(path)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(cat(&folders.project.join("open")));
    assert!(cat(&docs.join("note")));
    assert!(!cat(&secret.join("key")));
    assert!(!cat(&legacy.join(ENGINE_DATABASE)));
}

#[test]
fn a_hidden_folder_outside_the_project_or_gone_refuses_the_launch() {
    let folders = folders();
    let outside = folders.root.join("outside");
    fs::create_dir(&outside).unwrap();
    let hidden = |path: &Path| LaunchPaths {
        policy: Default::default(),
        reads: Vec::new(),
        hidden: vec![text(path)],
    };
    assert_eq!(
        invalid_code(build(&folders, &hidden(&outside))),
        "hidden_path_outside_project"
    );
    assert_eq!(
        invalid_code(build(&folders, &hidden(&folders.project.join("gone")))),
        "hidden_path_missing"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_hidden_folder_with_tracked_files_refuses_the_launch() {
    let folders = folders();
    fs::write(folders.project.join("secret/key"), "held").unwrap();
    git(&folders.project, &["add", "secret/key"]);
    let paths = LaunchPaths {
        policy: Default::default(),
        reads: Vec::new(),
        hidden: vec![text(&folders.project.join("secret"))],
    };
    assert_eq!(invalid_code(build(&folders, &paths)), "hidden_path_tracked");
}

#[test]
fn a_launch_takes_the_saved_choices_and_refuses_what_it_cannot_hold() {
    let folders = folders();
    with_policies(folders.layout.state_root(), |policies, storage| {
        let save = |policy: Option<&str>, version| {
            let policy = policy.map(str::to_owned);
            policies
                .save(
                    "project-ui",
                    PROJECT.to_owned(),
                    policy,
                    vec![],
                    vec![],
                    version,
                )
                .unwrap()
        };
        let launched = || launch_paths(storage, PROJECT).map(|paths| paths.policy().clone());
        let new = launched().unwrap();
        assert_eq!(new, super::new_project_policy());
        assert_eq!(new.network, AgentNetwork::Open);
        let chosen = r#"{"access":"sandboxed","toolchains":[{"toolchain":"node","allowed":false}],"network":"none"}"#;
        save(Some(chosen), 0);
        let held = launched().unwrap();
        assert_eq!(held.access, AgentAccess::Sandboxed);
        assert_eq!(held.network, AgentNetwork::None);
        assert_eq!(held.toolchains.len(), 1);
        save(Some(r#"{"access":"full","toolchains":[]}"#), 1);
        let expected = AgentAccess::Full
            .refusal()
            .map_or(super::FULL_UNSERVED, |(_, code)| code);
        let code = expected.into();
        assert_eq!(launched(), Err(Refusal::Failed { code }));
    });
}

#[test]
fn the_choices_of_a_project_never_saved_are_a_new_projects_and_full_is_not_offered() {
    let folders = tempfile::tempdir().unwrap();
    fs::write(folders.path().join("Cargo.toml"), "[package]\n").unwrap();
    let homes = ToolHomes::at(folders.path());
    let seen = super::choices::choices(None, folders.path(), &homes).unwrap();
    let new = super::new_project_policy();
    assert_eq!(seen.access, new.access.id());
    assert_eq!(seen.network, "open");
    let full = seen.levels.iter().find(|level| level.id == "full").unwrap();
    assert!(!full.unavailable.is_empty());
    let allowed: Vec<(&str, bool, bool)> = seen
        .toolchains
        .iter()
        .map(|row| (row.id.as_str(), row.used, row.allowed))
        .collect();
    assert_eq!(
        allowed,
        [
            ("rust", true, true),
            ("node", false, false),
            ("python", false, false)
        ]
    );
    let saved = r#"{"access":"sandboxed","network":"none","toolchains":[{"toolchain":"rust","allowed":false}]}"#;
    let seen = super::choices::choices(Some(saved), folders.path(), &homes).unwrap();
    assert_eq!(
        (seen.access.as_str(), seen.network.as_str()),
        ("sandboxed", "none")
    );
    assert!(seen.toolchains.iter().all(|row| !row.allowed));
}
