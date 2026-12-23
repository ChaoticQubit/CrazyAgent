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
    let out = tui(&base, &[]);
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
