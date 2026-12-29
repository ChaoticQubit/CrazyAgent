//! The host the shell starts or reaches, by the starter every client shares.

pub use host_client::sidecar::{Link, Sidecar, open};

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    #[cfg(unix)]
    use host_client::session::{Phase, Session, State, Timing};
    use host_client::sidecar::{LinkError, host_program_beside, host_program_for};
    use std::collections::BTreeMap;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;
    use std::time::Duration;

    pub(crate) fn block_on<T>(work: impl std::future::Future<Output = T>) -> T {
        let mut single = tokio::runtime::Builder::new_current_thread();
        let runtime = single.enable_all().build().expect("a test runtime");
        runtime.block_on(work)
    }

    /// Cargo's target folder, the one above this test binary that holds `CACHEDIR.TAG`.
    fn target_root() -> PathBuf {
        std::env::current_exe()
            .unwrap()
            .ancestors()
            .find(|folder| folder.join("CACHEDIR.TAG").is_file())
            .expect("the test binary lies under cargo's target folder")
            .to_path_buf()
    }

    /// The real host binary, built once per process into a target folder of its own, so the
    /// build never replaces a binary another test of the same run is starting.
    pub(crate) fn host_binary() -> &'static Path {
        static BUILT: OnceLock<PathBuf> = OnceLock::new();
        BUILT.get_or_init(|| {
            let cargo = std::env::var_os("CARGO").expect("cargo sets CARGO for a test");
            let built = Command::new(cargo)
                .args([
                    "build",
                    "-p",
                    "crazyagent-host",
                    "--bin",
                    "crazyagent-host",
                    "--features",
                    "test-support",
                    "--locked",
                    "--message-format=json-render-diagnostics",
                    "--target-dir",
                ])
                .arg(target_root().join("host-under-test"))
                .stderr(Stdio::inherit())
                .output()
                .unwrap();
            assert!(built.status.success(), "the host binary builds");
            let program = String::from_utf8(built.stdout)
                .unwrap()
                .lines()
                .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
                .filter(|message| message["target"]["name"] == "crazyagent-host")
                .find_map(|message| message["executable"].as_str().map(PathBuf::from))
                .expect("cargo reports the host executable");
            assert!(
                program.is_file(),
                "the host binary is at {}",
                program.display()
            );
            program
        })
    }

    pub(crate) fn fixture_env(base: &Path) -> BTreeMap<&'static str, PathBuf> {
        BTreeMap::from([
            ("HOME", base.to_path_buf()),
            ("XDG_DATA_HOME", base.to_path_buf()),
            ("LOCALAPPDATA", base.to_path_buf()),
            ("CRAZYAGENT_HOME", base.join("legacy")),
        ])
    }

    pub(crate) fn host_over(base: &Path) -> Command {
        let mut command = Command::new(host_binary());
        command.envs(fixture_env(base));
        command
    }

    #[test]
    fn the_host_is_found_beside_the_resolved_shell() {
        let real = tempfile::tempdir().unwrap();
        let exe = real.path().join("shell");
        std::fs::write(&exe, b"").unwrap();
        let resolved = real.path().canonicalize().unwrap();
        assert_eq!(
            host_program_for(&exe).unwrap().parent(),
            Some(resolved.as_path())
        );
        assert!(host_program_for(&real.path().join("absent")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_launch_finds_the_host_beside_the_target() {
        let installed = tempfile::tempdir().expect("an install folder");
        let shell = installed.path().join("shell");
        std::fs::File::create(&shell).expect("the shell");
        let elsewhere = tempfile::tempdir().expect("a launch folder");
        let launcher = elsewhere.path().join("shell");
        std::os::unix::fs::symlink(&shell, &launcher).expect("a launcher");
        let found = host_program_for(&launcher).expect("a host");
        let beside = installed.path().canonicalize().expect("its canonical path");
        assert_eq!(found.parent(), Some(beside.as_path()));
    }

    #[test]
    fn the_host_comes_up_with_the_sidecar_and_stops_with_it() {
        let base = tempfile::tempdir().unwrap();
        let sidecar = Sidecar::launch(host_over(base.path())).unwrap();
        let endpoint = sidecar.endpoint().to_path_buf();
        #[cfg(unix)]
        assert!(endpoint.exists(), "the host's socket exists once it serves");
        assert!(
            endpoint.with_file_name("host.lock").is_file(),
            "the host's single-instance lock file exists"
        );
        drop(sidecar);
        let gone = block_on(bus_gateway::listener::connect(
            &endpoint,
            Duration::from_secs(2),
        ));
        assert!(gone.is_err(), "nothing answers once the sidecar is dropped");
        let again = Sidecar::launch(host_over(base.path())).unwrap();
        assert_eq!(again.endpoint(), endpoint);
    }

    #[cfg(unix)]
    #[test]
    fn the_shell_connects_with_the_desktop_capability() {
        let base = tempfile::tempdir().unwrap();
        let sidecar = Sidecar::launch(host_over(base.path())).unwrap();
        let session = Session::new(
            Ok(sidecar.endpoint().to_path_buf()),
            Box::new(|| false),
            Timing::default(),
        );
        block_on(async {
            assert_eq!(session.status().await["state"], "connected");
            let input = serde_json::json!({});
            let answer = session
                .call("keys-help", Phase::Render, "workflow.runs", &input)
                .await;
            assert!(answer["reply"]["refused"].is_object(), "{answer}");
            assert_eq!(session.state(), State::Connected);
        });
    }

    #[test]
    fn the_host_helper_builds_apart_from_the_binaries_under_test() {
        let shared = target_root().join("debug");
        assert!(
            !host_binary().starts_with(shared),
            "{}",
            host_binary().display()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_host_with_no_home_is_reported_with_its_reason() {
        let mut command = Command::new(host_binary());
        command.env_clear();
        let Err(LinkError::Refused(text)) = Sidecar::launch(command) else {
            panic!("a host with no base must exit");
        };
        assert!(text.contains("layout_base_missing"), "{text}");
    }

    #[test]
    fn a_missing_program_is_a_spawn_error() {
        let gone = Path::new("no-such-dir").join("crazyagent-host");
        assert!(matches!(Sidecar::start(&gone), Err(LinkError::Spawn(_))));
    }

    #[test]
    fn the_host_program_sits_beside_the_shell() {
        let program = host_program_beside(Path::new("/x/shell"));
        assert_eq!(program.parent(), Some(Path::new("/x")));
        assert_eq!(
            program.file_name().unwrap().to_string_lossy(),
            format!("crazyagent-host{}", std::env::consts::EXE_SUFFIX)
        );
    }

    fn failure_of(link: Link) -> String {
        match link {
            Link::Failed(reason) => reason,
            Link::Serving(endpoint) => panic!("serving at {}", endpoint.display()),
        }
    }

    #[test]
    fn a_start_error_becomes_a_failed_status_with_its_reason() {
        let base = tempfile::tempdir().unwrap();
        let exe = base.path().join("shell");
        std::fs::write(&exe, b"").unwrap();
        let (sidecar, link) = open(Ok(exe));
        assert!(sidecar.is_none());
        let reason = failure_of(link);
        assert!(reason.starts_with("host_spawn_failed"), "{reason}");
    }

    #[test]
    fn an_unresolvable_shell_path_becomes_a_failed_status() {
        let (sidecar, link) = open(Err(io::Error::other("no exe")));
        assert!(sidecar.is_none());
        assert_eq!(failure_of(link), "host_program_unresolved no exe");
        let gone = tempfile::tempdir().unwrap().path().join("absent");
        let (_, link) = open(Ok(gone));
        let reason = failure_of(link);
        assert!(reason.starts_with("host_program_unresolved"), "{reason}");
    }

    #[cfg(unix)]
    #[test]
    fn a_host_that_exits_at_once_becomes_a_failed_status_with_what_it_said() {
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().unwrap();
        let exe = base.path().join("shell");
        std::fs::write(&exe, b"").unwrap();
        let host = host_program_beside(&exe.canonicalize().unwrap());
        std::fs::write(&host, "#!/bin/sh\necho host_already_running >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&host, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (sidecar, link) = open(Ok(exe));
        assert!(sidecar.is_none());
        let reason = failure_of(link);
        assert!(reason.contains("host_already_running"), "{reason}");
    }
}
