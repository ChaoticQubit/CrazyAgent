use crate::perf_kit::{Row, SAMPLES, time};
use crate::service::{
    Hooks, Repair, Service, ServiceError, failure, link_cli, persistable, transient,
    write_definition,
};
use kernel_common::Platform;
use std::hint::black_box;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const FILES: usize = 10;
const ONE: usize = 1;
const SHELL_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
const ON_IMAGE: &str = "/Volumes/CrazyAgent/CrazyAgent.app/Contents/MacOS/crazyagent";
const CONTROL_TEXT: &str = "a control text of one hundred and twenty bytes that both twins copy and format the same way, so a row shows the binary!.";

fn row(name: &'static str, batch: usize) -> Row {
    Row {
        layer: 1,
        module: "processes",
        name,
        batch,
    }
}

fn no_version(_root: &Path) -> Option<String> {
    None
}

fn prepare_root(root: &Path) -> Result<(), ServiceError> {
    private_folder(root)?;
    private_folder(&root.join("logs"))
}

fn private_folder(path: &Path) -> Result<(), ServiceError> {
    std::fs::create_dir_all(path).map_err(|error| failure(error.to_string()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|error| failure(error.to_string()))
}

fn is_private_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_dir() && metadata.permissions().mode() & 0o777 == 0o700)
}

/// The engine checks every row passes: no engine version known at any root, and private
/// folders made and read with mode 0700, as the engine's own checks do.
const HOOKS: Hooks = Hooks {
    reported_version: no_version,
    prepare_root,
    private_folder,
    is_private_folder,
};

fn executable(path: &Path) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.to_path_buf()
}

/// A login service that is never registered with launchd: a unique label, and an engine,
/// data root and definition file inside a private temporary home. Input: the home.
/// Output: the service.
fn stand_in(home: &Path, definition: &str) -> Service {
    Service {
        platform: Platform::MacOs,
        name: format!("dev.crazyagent.engine.perf-{}", std::process::id()),
        executable: executable(&home.join("app").join("crazyagent")),
        root: home.join("engine"),
        path: SHELL_PATH.into(),
        home: Some(home.to_path_buf()),
        definition: home.join("LaunchAgents").join(definition),
        user: None,
    }
}

/// Times the service.cli_link.link_cli_repoint row alone on a stand-in service in a
/// temporary home, after the full setup, a one second wait and the settle check.
/// Prints one PERF line and asserts no time.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn service_calls() {
    let home = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(home.path()).unwrap();
    let service = stand_in(&home, "perf.plist");
    let absent = stand_in(&home, "absent.plist");
    let text = service.definition_text().unwrap();
    write_definition(&service.definition, &text, Platform::MacOs).unwrap();
    let _other = executable(&home.join("other").join("crazyagent"));
    let bin = home.join("local-bin");
    let repointed = executable(&home.join("app-other").join("crazyagent"));
    std::fs::create_dir_all(home.join("socket-folder")).unwrap();
    let socket = home.join("socket-folder").join("engine.sock");
    let _listener = crate::spawn_gate::bind_unix_std(&socket).unwrap();
    assert!(service.current() && !service.throttled() && service.broken_program().is_none());
    assert_eq!(
        service.installed_program(),
        Some(service.executable.clone())
    );
    assert!(!service.runs_another_program() && !service.may_replace(&HOOKS));
    assert_eq!(
        service.repair(&service.executable, true, false, &HOOKS),
        Repair::Start
    );
    assert!(!absent.status().unwrap().installed && absent.uninstall().is_ok());
    assert!(absent.stop().is_ok() && transient(Path::new(ON_IMAGE)));
    assert_eq!(
        persistable(&service.executable, &service.root, None, &HOOKS).unwrap(),
        service.executable
    );
    assert_eq!(
        link_cli(&service.executable, &bin).unwrap(),
        bin.join("crazyagent")
    );
    assert_eq!(CONTROL_TEXT.len(), 120);
    std::thread::sleep(std::time::Duration::from_secs(1));
    settle_past(&[repointed.as_path(), repointed.parent().unwrap()]);
    let mut flip = false;
    time(
        &row("service.cli_link.link_cli_repoint", ONE),
        SAMPLES,
        || {
            flip = !flip;
            let named = if flip {
                &repointed
            } else {
                &service.executable
            };
            black_box(link_cli(named, &bin).unwrap());
        },
    );
}

/// Times the service calls that can reach a full disk flush on some branch: the persistable
/// check of the executable (its copy step syncs) and a definition write. They run in their
/// own process, after every `service_calls` pass, so a flush never lands inside the other
/// rows. Prints one PERF line per call and asserts no time.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn service_flush_calls() {
    let home = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(home.path()).unwrap();
    let service = stand_in(&home, "perf.plist");
    let text = service.definition_text().unwrap();
    time(&row("service.persistable", FILES), SAMPLES, || {
        black_box(persistable(&service.executable, &service.root, None, &HOOKS).unwrap());
    });
    time(&row("service.write_definition", ONE), SAMPLES, || {
        write_definition(&service.definition, &text, Platform::MacOs).unwrap();
    });
}

/// Asserts the wall clock is in a later second than the last change of every entry given,
/// so a reader that keeps answers only for settled entries keeps them for the row that
/// follows. Input: the entries. Panics when any entry changed in the current second.
fn settle_past(entries: &[&Path]) {
    use std::os::unix::fs::MetadataExt;
    let changed = entries
        .iter()
        .map(|entry| std::fs::symlink_metadata(entry).unwrap().ctime())
        .max()
        .unwrap();
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = i64::try_from(since.unwrap().as_secs()).unwrap();
    assert!(
        changed < now,
        "the repoint executable changed at {changed}, now {now}"
    );
}
