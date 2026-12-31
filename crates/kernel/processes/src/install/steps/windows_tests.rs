use super::*;
use crate::install::{InstallRecipe, TEMPLATE_MISMATCH, Verb};

/// On Windows the npm template takes Node's own `npm.cmd`, the npm every Windows Node ships,
/// for an install and an update alike, with the same arguments and prefix as on Unix; an
/// `npm` with no `.cmd` is not the installer there.
#[test]
fn npm_on_windows_is_the_npm_cmd_node_ships() {
    let node = PathBuf::from(r"C:\Program Files\nodejs");
    let prefix = PathBuf::from(r"C:\engine\setup\harnesses");
    let paths = |program: &str| InstallPaths {
        program: Some(node.join(program)),
        npm_prefix: Some(prefix.clone()),
        ..InstallPaths::default()
    };
    for verb in [Verb::Install, Verb::Update] {
        let recipe = InstallRecipe::NpmGlobal {
            package: "@openai/codex".to_owned(),
            version: String::new(),
            verb,
            flags: Vec::new(),
        };
        assert_eq!(
            steps(&recipe, &paths("npm.cmd")),
            Ok(vec![Step {
                program: node.join("npm.cmd"),
                args: vec!["install".into(), "-g".into(), "@openai/codex".into()],
                env: vec![("npm_config_prefix", prefix.clone().into_os_string())],
            }]),
            "{verb:?}"
        );
        assert_eq!(
            steps(&recipe, &paths("npm")),
            Err(TEMPLATE_MISMATCH),
            "{verb:?}"
        );
    }
}

/// On Windows a download and its unpack run the curl and the tar of the system folder, as
/// the system names it, never a Unix path.
#[test]
fn a_download_on_windows_runs_the_system_folders_curl_and_tar() {
    let system = crazyagent_win_sandbox::system_folder().expect("the system folder");
    let recipe = InstallRecipe::NodeArchive {
        version: "26.13.1".to_owned(),
        target: "aarch64-apple-darwin".to_owned(),
        sha256: "743f85035a1996ecb350659e01cd9faea9709829be09b1b4b03c73eaf3c9cd73".to_owned(),
    };
    let paths = InstallPaths {
        archive: Some(PathBuf::from(r"C:\engine\stage\archive.tar.gz")),
        out: Some(PathBuf::from(r"C:\engine\stage\out")),
        source: Some("https://example.test/node.tar.gz".to_owned()),
        ..InstallPaths::default()
    };
    let programs: Vec<PathBuf> = steps(&recipe, &paths)
        .expect("the download steps")
        .into_iter()
        .map(|step| step.program)
        .collect();
    assert_eq!(programs, [system.join("curl.exe"), system.join("tar.exe")]);
}

/// The system's curl on Windows is the system folder's `curl.exe` with nothing inherited:
/// only the Windows folder Winsock reads and the system folder as `PATH`.
#[test]
fn the_system_curl_on_windows_has_only_the_windows_folder_and_path() {
    let system = crazyagent_win_sandbox::system_folder().expect("the system folder");
    let windows = system.parent().expect("inside Windows");
    let command = system_curl();
    assert_eq!(command.get_program(), system.join("curl.exe"));
    let mut envs: Vec<_> = command.get_envs().collect();
    envs.sort();
    assert_eq!(
        envs,
        [
            (std::ffi::OsStr::new("PATH"), Some(system.as_os_str())),
            (
                std::ffi::OsStr::new("SystemRoot"),
                Some(windows.as_os_str())
            ),
        ]
    );
}
