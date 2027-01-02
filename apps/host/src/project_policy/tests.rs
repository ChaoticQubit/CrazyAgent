#[cfg(unix)]
use super::LaunchPaths;
use super::{PolicyCaps, launch_paths};
use crate::layout::HostLayout;
#[cfg(unix)]
use crate::layout::{LayoutScope, agent_sandbox};
use crate::sdk_storage::{HostLog, StorageCaps};
use kernel_common::names::ENGINE_DATABASE;
#[cfg(unix)]
use kernel_sandbox::error::SandboxError;
#[cfg(unix)]
use kernel_sandbox::net::SandboxNetwork;
use kernel_sandbox::policy::{AgentAccess, AgentNetwork};
use kernel_sandbox::profile::consts::HIDDEN_UNHELD;
#[cfg(unix)]
use kernel_sandbox::profile::installed::InstalledSandbox;
use kernel_sandbox::toolchains::ToolHomes;
use kernel_storage::fs_home::home;
use kernel_storage::namespace;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::project_policy::Provide;
use sdk::generated::storage::Provide as _;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

const PROJECT: &str = "process-1";

pub(super) struct Folders {
    _temp: tempfile::TempDir,
    #[cfg(unix)]
    root: PathBuf,
    pub(super) layout: HostLayout,
    pub(super) project: PathBuf,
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

pub(super) fn folders() -> Folders {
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
        #[cfg(unix)]
        root,
        layout,
        project,
    }
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

/// A project's head record as the projects plugin lays it out: version 1, the id, the folder
/// name and no repositories.
fn head(id: &str, name: &str) -> Vec<u8> {
    let mut bytes = vec![1, u8::try_from(id.len()).unwrap()];
    bytes.extend_from_slice(id.as_bytes());
    bytes.extend_from_slice(&u16::try_from(name.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(name.as_bytes());
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

fn with_policies<T>(
    folders: &Folders,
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
    home::initialize(&db).unwrap();
    let tx = db.transaction().unwrap();
    home::set_home(&tx, folders.project.parent().unwrap()).unwrap();
    let log = HostLog::writing(&tx, Box::new(|_| Ok(())), |revision| {
        Ok(format!(
            r#"{{"cursor":{revision},"request_id":"r{revision}","client_id":"row"}}"#
        ))
    });
    let storage = StorageCaps::new(&log, 7);
    storage
        .put("projects", format!("p/{PROJECT}"), head(PROJECT, "project"))
        .unwrap();
    run(
        &PolicyCaps {
            copying: None,
            storage: &storage,
            state: &tx,
            state_root: folders.layout.state_root(),
        },
        &storage,
    )
}

#[cfg(unix)]
pub(super) fn build(
    folders: &Folders,
    paths: &LaunchPaths,
) -> Result<InstalledSandbox, SandboxError> {
    let _scope = LayoutScope::enter(&folders.layout);
    let run = folders.layout.agents().join("run");
    let profile = folders.layout.profiles().join("agent.sb");
    fs::write(&profile, "").unwrap();
    agent_sandbox(
        &folders.layout,
        &folders.project,
        &folders
            .project
            .join(".crazyagent")
            .join("worktrees")
            .join("w"),
        &run.join("home"),
        &run.join("tmp"),
        SandboxNetwork::Open,
        &profile,
        paths,
    )
}

/// A program runs in the sandbox where the agent may read its folder or write it, and the host gives
/// a run the servers whose folders it opens by the same answer.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_folder_an_agent_writes_counts_as_one_its_programs_run_in() {
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Stdio;

    let folders = folders();
    let installed = build(&folders, &LaunchPaths::default()).unwrap();
    let worktree = folders.project.join(".crazyagent/worktrees/w");
    for (folder, runs) in [
        (folders.layout.agents().join("run/tmp/tools"), true),
        (folders.root.join("elsewhere"), false),
    ] {
        fs::create_dir(&folder).unwrap();
        let program = folder.join("server");
        fs::write(&program, "#!/bin/sh\necho served\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let mut server = std::process::Command::new(&program);
        server.current_dir(&worktree);
        let mut server = installed.wrap(&server).unwrap();
        server.stdin(Stdio::null());
        server.stdout(Stdio::piped()).stderr(Stdio::piped());
        let (child, held) = kernel_sandbox::profile::warden::contained(&mut server).unwrap();
        let ran = child.wait_with_output().unwrap();
        let held = held.expect("what ends the run");
        assert_eq!(held.end(), Ok(()), "{folder:?}: {ran:?}");
        assert_eq!(ran.stdout == b"served\n", runs, "{folder:?}: {ran:?}");
        let opened =
            super::caches::opens(installed.sandbox(), [&folders.project, &worktree], &folder);
        assert_eq!(opened, runs, "{folder:?}");
    }
}

#[cfg(unix)]
fn invalid_code(result: Result<InstalledSandbox, SandboxError>) -> String {
    match result {
        Err(SandboxError::Invalid(code)) => code,
        other => panic!("{:?}", other.map(drop)),
    }
}

/// The refusal of a level that cannot run on this computer.
fn unavailable() -> Refusal {
    Refusal::Failed {
        code: kernel_sandbox::policy::AGENT_ACCESS_UNAVAILABLE.to_owned(),
    }
}

#[test]
fn a_save_is_checked_versioned_and_read_back() {
    let folders = folders();
    let secret = text(&folders.project.join("secret"));
    with_policies(&folders, |policies, storage| {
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
        let relative = match HIDDEN_UNHELD {
            true => "hidden_paths_need_macos",
            false => "hidden_path_not_absolute",
        };
        assert_eq!(code(save(None, &[], &["secret"], 0)), relative);
        let (hidden, kept): (&[&str], _) = match HIDDEN_UNHELD {
            true => (&[], Vec::new()),
            false => (&[&secret, &secret], vec![secret.clone()]),
        };
        let state = text(folders.layout.state_root());
        assert!(
            save(None, &[&state], &[], 0).is_err(),
            "the state root stays closed"
        );
        assert_eq!(save(None, &[], hidden, 0), Ok(1));
        assert_eq!(code(save(None, &[], &[], 0)), "stale_revision");
        let stored = policies.get("project-ui", PROJECT.to_owned()).unwrap();
        assert_eq!((stored.hidden_paths, stored.version), (kept.clone(), 1));
        assert_eq!(stored.hidden_unheld, HIDDEN_UNHELD);
        let shell = policies.shell("project-ui", PROJECT.to_owned()).unwrap();
        assert_eq!(shell.unserved.as_deref(), crate::layout::shell_unserved());
        let shuts = cfg!(target_os = "linux") && !kept.is_empty();
        assert_eq!(shell.hidden_shuts_folder, shuts);
        assert_eq!(save(None, &[], &[], 1), Ok(2));
        let shell = policies.shell("project-ui", PROJECT.to_owned()).unwrap();
        assert!(!shell.hidden_shuts_folder, "nothing is hidden");
        assert!(shell.git_reads_only);
        assert_eq!(shell.editor_runs, cfg!(target_os = "macos"));
        assert_eq!(save(None, &[], hidden, 2), Ok(3));
        let launched = launch_paths(storage, PROJECT);
        match AgentAccess::Sandboxed.refusal() {
            None => assert_eq!(launched.unwrap().hidden, kept),
            Some(_) => assert_eq!(launched.err(), Some(unavailable())),
        }
        assert!(!kernel_plugin_host::manifest::is_plugin_id(super::OWNER));
    });
}

#[cfg(unix)]
#[test]
fn a_projects_page_is_told_whether_git_ever_tracked_a_folder() {
    let folders = folders();
    let secret = text(&folders.project.join("secret"));
    with_policies(&folders, |policies, _| {
        let asked =
            |project: &str| policies.folder_history("project-ui", project.into(), secret.clone());
        assert_eq!(asked(PROJECT), Ok(Some(false)));
        fs::write(folders.project.join("secret/key"), "held").unwrap();
        git(&folders.project, &["add", "secret/key"]);
        git(&folders.project, &["commit", "-q", "-m", "in"]);
        git(&folders.project, &["rm", "-q", "--cached", "secret/key"]);
        git(&folders.project, &["commit", "-q", "-m", "out"]);
        assert_eq!(asked(PROJECT), Ok(Some(true)));
        assert!(asked("process-2").is_err());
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
        editor: false,
        policy: Default::default(),
        reads: vec![text(&work), text(&docs), text(&legacy)],
        hidden: vec![text(&secret)],
        asking: None,
        tool: None,
        agent: None,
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

#[cfg(unix)]
#[test]
fn a_hidden_folder_outside_the_project_or_gone_refuses_the_launch() {
    let folders = folders();
    let outside = folders.root.join("outside");
    fs::create_dir(&outside).unwrap();
    let hidden = |path: &Path| LaunchPaths {
        editor: false,
        policy: Default::default(),
        reads: Vec::new(),
        hidden: vec![text(path)],
        asking: None,
        tool: None,
        agent: None,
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
        editor: false,
        policy: Default::default(),
        reads: Vec::new(),
        hidden: vec![text(&folders.project.join("secret"))],
        asking: None,
        tool: None,
        agent: None,
    };
    assert_eq!(invalid_code(build(&folders, &paths)), "hidden_path_tracked");
}

#[test]
fn a_launch_takes_the_saved_choices_and_refuses_what_it_cannot_hold() {
    let folders = folders();
    with_policies(&folders, |policies, storage| {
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
        if cfg!(windows) {
            assert_eq!(launched(), Err(unavailable()));
            assert_eq!(save(None, 0), 1);
            assert_eq!(launched(), Err(unavailable()));
            return;
        }
        let new = launched().unwrap();
        assert_eq!(new, kernel_sandbox::policy::AgentPolicy::default());
        assert_eq!(new.access, AgentAccess::Sandboxed);
        assert_eq!(new.network, AgentNetwork::Open);
        let chosen = r#"{"access":"sandboxed","toolchains":[{"toolchain":"node","allowed":false}],"network":"none"}"#;
        save(Some(chosen), 0);
        let held = launched().unwrap();
        assert_eq!(held.access, AgentAccess::Sandboxed);
        assert_eq!(held.network, AgentNetwork::None);
        assert_eq!(held.toolchains.len(), 1);
        let full = r#"{"access":"full","toolchains":[]}"#;
        let raised = policies.save(
            "project-ui",
            PROJECT.to_owned(),
            Some(full.to_owned()),
            vec![],
            vec![],
            1,
        );
        let code = "project_policy_full_needs_warning".into();
        assert_eq!(raised, Err(Refusal::Rejected { code }));
        let warned = |warning: &str, policy: &str| {
            policies.save_full_access(
                "project-ui",
                warning.to_owned(),
                PROJECT.to_owned(),
                policy.to_owned(),
                vec![],
                vec![],
                1,
            )
        };
        let git_reads_only = || {
            let shell = policies.shell("project-ui", PROJECT.to_owned());
            shell.unwrap().git_reads_only
        };
        let code = "project_policy_warning_missing".into();
        assert_eq!(warned("yes", full), Err(Refusal::Rejected { code }));
        let code = "project_policy_not_full".into();
        let lower = warned(super::FULL_ACCESS_WARNING, chosen);
        assert_eq!(lower, Err(Refusal::Rejected { code }));
        assert_eq!(launched().unwrap().access, AgentAccess::Sandboxed);
        match AgentAccess::Full.refusal() {
            None => {
                assert!(git_reads_only(), "a sandboxed shell only reads");
                warned(super::FULL_ACCESS_WARNING, full).unwrap();
                assert!(!git_reads_only(), "a Full access shell may write");
                assert_eq!(launched().unwrap().access, AgentAccess::Full);
            }
            Some((_, code)) => {
                let code = code.into();
                let refused = warned(super::FULL_ACCESS_WARNING, full);
                assert_eq!(refused, Err(Refusal::Rejected { code }));
                assert_eq!(launched().unwrap().access, AgentAccess::Sandboxed);
            }
        }
    });
}

#[test]
fn the_choices_of_a_project_never_saved_are_a_new_projects_and_full_is_not_offered() {
    let folders = tempfile::tempdir().unwrap();
    fs::write(folders.path().join("Cargo.toml"), "[package]\n").unwrap();
    let homes = ToolHomes::at(folders.path());
    let seen = super::choices::choices(None, folders.path(), &homes).unwrap();
    assert_eq!(seen.access, AgentAccess::Sandboxed.id());
    assert_eq!(seen.network, "open");
    let full = seen.levels.iter().find(|level| level.id == "full").unwrap();
    assert_eq!(
        full.unavailable,
        AgentAccess::Full.unavailable().unwrap_or_default()
    );
    assert_ne!(seen.access, "full");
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

#[test]
fn a_project_that_does_not_exist_is_refused_not_answered_with_defaults() {
    let folders = folders();
    with_policies(&folders, |policies, _| {
        let unknown = Refusal::Rejected {
            code: super::PROJECT_UNKNOWN.to_owned(),
        };
        for id in ["gone-1", "Not An Id"] {
            assert!(policies.get("project-ui", id.to_owned()).is_err());
        }
        assert_eq!(
            policies.get("project-ui", "gone-1".to_owned()).err(),
            Some(unknown.clone())
        );
        let saved = policies.save("project-ui", "gone-1".to_owned(), None, vec![], vec![], 0);
        assert_eq!(saved, Err(unknown));
        let kept = policies.get("project-ui", PROJECT.to_owned()).unwrap();
        assert_eq!((kept.version, kept.hidden_paths.len()), (0, 0));
    });
}

#[cfg(unix)]
#[test]
fn a_save_refuses_a_hidden_folder_the_launch_would_refuse() {
    let folders = folders();
    let outside = folders.root.join("outside");
    fs::create_dir(&outside).unwrap();
    let link = folders.project.join("link");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let tracked = folders.project.join("tracked");
    fs::create_dir(&tracked).unwrap();
    fs::write(tracked.join("file"), "held").unwrap();
    git(&folders.project, &["add", "tracked/file"]);
    with_policies(&folders, |policies, _| {
        let code = |hidden: &Path| match policies.save(
            "project-ui",
            PROJECT.to_owned(),
            None,
            vec![],
            vec![text(hidden)],
            0,
        ) {
            Err(Refusal::Rejected { code }) => code,
            other => panic!("{other:?}"),
        };
        assert_eq!(code(&outside), "hidden_path_outside_project");
        assert_eq!(code(&link), "hidden_path_outside_project");
        assert_eq!(code(&folders.project), "hidden_path_outside_project");
        assert_eq!(code(&folders.project.join("gone")), "hidden_path_missing");
        assert_eq!(code(&tracked), "hidden_path_tracked");
        assert_eq!(
            policies
                .get("project-ui", PROJECT.to_owned())
                .unwrap()
                .version,
            0
        );
    });
}

#[cfg(unix)]
#[test]
fn an_instruction_file_is_read_only_from_inside_the_project() {
    let folders = folders();
    let project = &folders.project;
    let outside = folders.root.join("outside.md");
    fs::write(&outside, "not yours").unwrap();
    fs::write(project.join("CLAUDE.md"), "rules\n").unwrap();
    std::os::unix::fs::symlink(&outside, project.join("AGENTS.md")).unwrap();
    fs::create_dir_all(project.join(".claude")).unwrap();
    fs::write(project.join(".claude/CLAUDE.md"), [0xff, 0xfe]).unwrap();
    with_policies(&folders, |policies, _| {
        let read = |name: &str| {
            policies.instruction_file("context-ui", PROJECT.to_owned(), name.to_owned())
        };
        let own = read("CLAUDE.md").unwrap();
        assert_eq!((own.found, own.chunks.concat().as_str()), (true, "rules\n"));
        let linked = read("AGENTS.md").unwrap();
        assert_eq!(linked.refused.as_deref(), Some("process_import_outside"));
        assert!(linked.chunks.is_empty());
        let binary = read(".claude/CLAUDE.md").unwrap();
        assert_eq!(binary.refused.as_deref(), Some("process_text_invalid"));
        assert!(!read("CLAUDE.local.md").unwrap().found);
        fs::write(project.join("CLAUDE.local.md"), "a".repeat(65_537)).unwrap();
        let large = read("CLAUDE.local.md").unwrap();
        assert_eq!(large.refused.as_deref(), Some("process_text_too_large"));
        for name in ["../outside.md", "secret", "/etc/hosts"] {
            assert_eq!(
                read(name).err(),
                Some(Refusal::Rejected {
                    code: super::NAME_REFUSED.to_owned()
                })
            );
        }
    });
}

#[cfg(unix)]
#[test]
fn a_started_programs_folder_is_read_only_when_it_is_named_plainly_and_apart_from_the_project() {
    let root = tempfile::tempdir().expect("a folder");
    let base = std::fs::canonicalize(root.path()).expect("a path");
    for folder in ["project/bin", "tools"] {
        std::fs::create_dir_all(base.join(folder)).expect("made");
    }
    std::os::unix::fs::symlink(base.join("tools"), base.join("linked")).expect("linked");
    let project = base.join("project");
    let programs = [
        base.join("tools/one"),
        base.join("tools/two"),
        base.join("linked/one"),
        base.join("tools/../tools/one"),
        base.join("project/bin/one"),
        base.join("one"),
    ];
    let paths = LaunchPaths::default().starting(
        programs.iter().map(std::path::PathBuf::as_path),
        [&project, &project],
    );
    assert_eq!(paths.reads, [base.join("tools").display().to_string()]);
}

#[test]
fn a_new_project_starts_on_its_own_branch_or_sandboxed_with_the_open_network() {
    let made = super::new_project_policy();
    let access = match AgentAccess::NEW_PROJECT.unavailable() {
        None => AgentAccess::NEW_PROJECT,
        Some(_) => AgentAccess::Sandboxed,
    };
    let expected = kernel_sandbox::policy::AgentPolicy {
        access,
        network: AgentNetwork::Open,
        ..kernel_sandbox::policy::AgentPolicy::default()
    };
    assert_eq!(made, expected);
}

#[cfg(target_os = "macos")]
#[test]
fn hidden_folders_whose_sandbox_rules_cannot_be_read_are_refused_at_save_and_at_start() {
    let folders = folders();
    let hidden: Vec<String> = (0..8)
        .map(|at| {
            let folder = folders.project.join(vec![format!("{at}sk"); 80].join("/"));
            fs::create_dir_all(&folder).unwrap();
            text(&folder)
        })
        .collect();
    let code = "hidden_path_profile_refused";
    with_policies(&folders, |policies, _| {
        let save = |hidden: &[String], version| {
            policies.save(
                "project-ui",
                PROJECT.to_owned(),
                None,
                vec![],
                hidden.to_vec(),
                version,
            )
        };
        let refused = save(&hidden, 0);
        assert!(
            matches!(&refused, Err(Refusal::Rejected { code: named }) if named == code),
            "{refused:?}"
        );
        assert_eq!(save(&hidden[..1], 0), Ok(1));
    });
    let mut paths = LaunchPaths::hiding(&hidden[0]);
    paths.hidden = hidden;
    assert_eq!(invalid_code(build(&folders, &paths)), code);
}

#[test]
fn a_projects_page_is_told_how_its_extra_folders_are_read_on_linux_alone() {
    let folders = folders();
    let docs = folders
        .project
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("docs");
    fs::create_dir(&docs).unwrap();
    with_policies(&folders, |policies, _| {
        let told = || {
            policies
                .read_folders("project-ui", PROJECT.to_owned())
                .unwrap()
        };
        assert!(told().is_empty());
        let reads = vec![text(&docs)];
        let saved = policies.save("project-ui", PROJECT.to_owned(), None, reads, vec![], 0);
        assert_eq!(saved, Ok(1));
        let paths: Vec<String> = told().into_iter().map(|folder| folder.path).collect();
        let listed = if cfg!(target_os = "linux") {
            vec![text(&docs)]
        } else {
            vec![]
        };
        assert_eq!(paths, listed);
        let gone = policies.read_folders("project-ui", "gone-1".to_owned());
        assert!(gone.is_err());
    });
}
