use std::io;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use kernel_processes::spawn_gate;

mod common;

use common::{Host, fixture_base, fixture_env, state_root};

/// Runs the TUI binary over a fixture base with arguments and collects what it wrote.
/// Inputs: the base and the arguments. Output: the status, stdout and stderr.
fn tui(base: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_crazyagent-tui"));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, value) in fixture_env(base) {
        command.env(name, value);
    }
    spawn_gate::output(&mut command).unwrap()
}

#[test]
fn the_host_helper_builds_apart_from_the_binaries_under_test() {
    let shared = Path::new(env!("CARGO_BIN_EXE_crazyagent-tui"))
        .parent()
        .unwrap();
    let host = common::host_binary();
    assert!(!host.starts_with(shared), "{}", host.display());
}

#[test]
fn the_tui_connects_to_the_real_host_that_refuses_the_close_probe() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    let serving = host.serving();
    let endpoint = bus_gateway::listener::host_endpoint(&state_root(&base));
    assert!(
        serving.contains(&endpoint.display().to_string()),
        "{serving}"
    );
    let out = tui(&base, &[]);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let answer = br#"{"refused":"session_unknown"}"#;
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("tui_connected reply_bytes={}\n", answer.len())
    );
}

#[test]
fn the_link_is_connected_only_on_a_reply_frame() {
    use crazyagent_tui::cli::{Link, link_of};
    let body = br#"{"refused":"session_unknown"}"#.to_vec();
    assert_eq!(
        link_of(Ok(body.clone())),
        Link::Connected {
            reply_bytes: body.len()
        }
    );
    let none = io::Error::new(io::ErrorKind::UnexpectedEof, "host_unanswered");
    assert_eq!(
        link_of(Err(none)).status_line(),
        "tui_connect_failed host_unanswered"
    );
}

#[cfg(unix)]
#[test]
fn the_tui_connects_to_a_host_that_answers_the_close_probe_with_a_frame() {
    use bus_gateway::listener::{self, ClientLimits};
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().unwrap();
    std::fs::set_permissions(folder.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let answer: &[u8] = br#"{"refused":"session_unknown"}"#;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let link = runtime.block_on(async {
        let limits = ClientLimits::default();
        let endpoint = listener::host_endpoint(folder.path());
        let bound = listener::bind(&endpoint, &limits).await.unwrap();
        let served = tokio::spawn(listener::serve(bound, limits, move |request| async move {
            assert_eq!(&request[4..], br#"{"op":"close","session":"probe"}"#);
            answer.to_vec()
        }));
        let link = crazyagent_tui::cli::connect(folder.path()).await;
        served.abort();
        link
    });
    assert_eq!(
        link,
        crazyagent_tui::cli::Link::Connected {
            reply_bytes: answer.len()
        }
    );
}

#[test]
fn the_tui_without_a_host_fails_and_says_so() {
    let (_folder, base) = fixture_base();
    let alone = base.join("crazyagent-tui");
    std::fs::copy(env!("CARGO_BIN_EXE_crazyagent-tui"), &alone).unwrap();
    let mut command = Command::new(&alone);
    command
        .envs(fixture_env(&base))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = spawn_gate::output(&mut command).unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let text = String::from_utf8(out.stderr).unwrap();
    assert!(text.starts_with("tui_connect_failed "), "{text}");
}

#[test]
fn the_tui_asks_the_socket_it_is_named() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    host.serving();
    let endpoint = bus_gateway::listener::host_endpoint(&state_root(&base));
    let (_other, elsewhere) = fixture_base();
    let named = tui(&elsewhere, &[endpoint.to_str().unwrap()]);
    assert!(named.status.success(), "{named:?}");
    let silent = tui(&base, &[elsewhere.join("absent.sock").to_str().unwrap()]);
    assert_eq!(silent.status.code(), Some(1));
}

#[test]
fn the_2_4_4_tui_word_opens_the_screens_and_names_no_socket() {
    let (_folder, base) = fixture_base();
    let mut host = Host::start(&base);
    host.serving();
    let out = tui(&base, &["tui"]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn the_tui_help_and_a_usage_error_are_plain() {
    let (_folder, base) = fixture_base();
    let help = tui(&base, &["--help"]);
    assert!(help.status.success());
    let help = String::from_utf8(help.stdout).unwrap();
    assert!(
        help.starts_with("usage: crazyagent-tui [SOCKET]\n"),
        "{help}"
    );
    assert!(help.contains("Ctrl-Q to quit"), "{help}");
    let wrong = tui(&base, &["--nope"]);
    assert_eq!(wrong.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(wrong.stderr).unwrap(),
        "usage: crazyagent-tui [SOCKET]\n"
    );
}

#[test]
fn the_connector_names_the_endpoint_the_host_serves() {
    assert_eq!(
        bus_gateway::listener::ENDPOINT_NAME,
        host::daemon::ENDPOINT_NAME
    );
}

#[cfg(unix)]
mod starting {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use bus_gateway::listener;
    use bus_gateway::owner_client::packet::owner_packet;
    use bus_gateway::owner_client::{open_root, read_capability};
    use kernel_processes::spawn_gate;

    use super::common::{fixture_base, fixture_env, host_binary, state_root};

    const WAIT: Duration = Duration::from_secs(20);

    /// A release folder in a fixture base: the client, and beside it the host when asked.
    /// Dropping it asks the host of that base to stop, so no row leaves one running.
    struct Installed {
        _folder: tempfile::TempDir,
        base: PathBuf,
        bundle: PathBuf,
    }

    fn place(from: &Path, to: &Path) {
        if std::fs::hard_link(from, to).is_err() {
            std::fs::copy(from, to).unwrap();
        }
    }

    fn block_on<T>(work: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(work)
    }

    impl Installed {
        fn new(with_host: bool) -> Self {
            let (folder, base) = fixture_base();
            let bundle = base.join("bundle");
            std::fs::create_dir(&bundle).unwrap();
            let client = Path::new(env!("CARGO_BIN_EXE_crazyagent-tui"));
            place(client, &bundle.join("crazyagent-tui"));
            if with_host {
                place(&host_binary(), &bundle.join("crazyagent-host"));
            }
            Self {
                _folder: folder,
                base,
                bundle,
            }
        }

        fn client(&self) -> Command {
            let mut command = Command::new(self.bundle.join("crazyagent-tui"));
            command
                .envs(fixture_env(&self.base))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            command
        }

        fn run(&self) -> Output {
            spawn_gate::output(&mut self.client()).unwrap()
        }

        fn endpoint(&self) -> PathBuf {
            listener::host_endpoint(&state_root(&self.base))
        }

        /// The hosts running from this bundle, whose path no other process has.
        fn hosts(&self) -> usize {
            let program = self.bundle.join("crazyagent-host");
            let found = Command::new("pgrep")
                .arg("-f")
                .arg(program)
                .output()
                .unwrap();
            String::from_utf8(found.stdout).unwrap().lines().count()
        }

        fn stop(&self) {
            let Ok(root) = open_root(&state_root(&self.base)) else {
                return;
            };
            let Ok(token) = read_capability(&root, 0) else {
                return;
            };
            let packet: String = owner_packet(b"CAO1", 0, &token)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            let body = format!(r#"{{"op":"stop","packet":"{packet}","agents":true}}"#);
            let _ = block_on(listener::exchange(&self.endpoint(), body.as_bytes(), WAIT));
        }
    }

    impl Drop for Installed {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn connected(out: &Output) {
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        assert!(
            out.stdout.starts_with(b"tui_connected reply_bytes="),
            "{out:?}"
        );
    }

    #[test]
    fn with_no_host_running_the_client_starts_the_one_beside_it_and_connects() {
        let installed = Installed::new(true);
        connected(&installed.run());
        assert_eq!(installed.hosts(), 1, "the host outlives the client");
        connected(&installed.run());
        assert_eq!(installed.hosts(), 1, "a running host is used, not doubled");
    }

    #[test]
    fn clients_that_start_at_once_end_with_one_host_and_all_connect() {
        let installed = Installed::new(true);
        let clients: Vec<_> = (0..4)
            .map(|_| spawn_gate::spawn(&mut installed.client()).unwrap())
            .collect();
        for client in clients {
            connected(&client.wait_with_output().unwrap());
        }
        assert_eq!(installed.hosts(), 1);
    }

    #[test]
    fn a_host_on_the_path_or_in_the_current_folder_is_never_run() {
        use std::os::unix::fs::PermissionsExt;
        let installed = Installed::new(false);
        let decoys = installed.base.join("decoys");
        std::fs::create_dir(&decoys).unwrap();
        let marker = installed.base.join("ran");
        let decoy = decoys.join("crazyagent-host");
        std::fs::write(&decoy, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
        std::fs::set_permissions(&decoy, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:.:/usr/bin:/bin", decoys.display());
        let out =
            spawn_gate::output(installed.client().env("PATH", path).current_dir(&decoys)).unwrap();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(
            said.starts_with("tui_connect_failed host_spawn_failed"),
            "{said}"
        );
        assert!(!marker.exists(), "a host found elsewhere was run");
    }

    /// A stand-in host on the fixture's endpoint that answers every request with `reply`,
    /// served from a thread of its own until the test process ends. Output: the requests it
    /// heard.
    fn stand_in(installed: &Installed, reply: String) -> Arc<Mutex<Vec<String>>> {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(state_root(&installed.base))
            .unwrap();
        let heard = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&heard);
        let endpoint = installed.endpoint();
        let (ready, serving) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            block_on(async move {
                let limits = listener::ClientLimits::default();
                let bound = listener::bind(&endpoint, &limits).await.unwrap();
                ready.send(()).unwrap();
                listener::serve(bound, limits, move |request| {
                    log.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&request[4..]).into_owned());
                    let reply = reply.clone().into_bytes();
                    async move { reply }
                })
                .await
            })
        });
        serving.recv().unwrap();
        heard
    }

    #[test]
    fn a_newer_host_is_left_alone_and_the_client_says_to_update() {
        let installed = Installed::new(true);
        let reply = r#"{"version":"999.0.0","build":"abcdef0","agents":0}"#;
        let heard = stand_in(&installed, reply.to_owned());
        let out = installed.run();
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(
            said.starts_with("tui_connect_failed host_newer_than_app"),
            "{said}"
        );
        assert_eq!(*heard.lock().unwrap(), [r#"{"op":"version"}"#]);
        assert_eq!(installed.hosts(), 0);
    }

    #[test]
    fn an_older_host_with_running_work_is_not_stopped_without_the_owners_word() {
        let installed = Installed::new(true);
        let reply = r#"{"version":"0.0.1","build":"abcdef0","agents":3}"#;
        let heard = stand_in(&installed, reply.to_owned());
        connected(&installed.run());
        let heard = heard.lock().unwrap();
        assert_eq!(
            heard.first().map(String::as_str),
            Some(r#"{"op":"version"}"#)
        );
        assert!(!heard.iter().any(|said| said.contains("stop")), "{heard:?}");
        assert_eq!(installed.hosts(), 0);
    }
}
