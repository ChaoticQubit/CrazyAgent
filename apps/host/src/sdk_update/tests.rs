use super::UpdateCaps;
use kernel_processes::update::{Channel, read_channel};
use kernel_processes::version::VERSION;
use sdk::Refusal;
use sdk::generated::update::{Provide, UpdateChannel};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::OnceLock;

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

fn serve(status: &'static str, body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/latest.json", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0_u8; 4096];
        let read = stream.read(&mut request).unwrap();
        assert!(read > 0);
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).unwrap();
    });
    url
}

fn checked(
    feed: fn(Channel) -> String,
) -> Result<Option<sdk::generated::update::AvailableUpdate>, Refusal> {
    let root = tempfile::tempdir().unwrap();
    let caps = UpdateCaps {
        state_root: root.path(),
        feed,
    };
    caps.check("screen")
}

#[test]
fn a_picked_channel_is_the_one_read_back() {
    let root = tempfile::tempdir().unwrap();
    let caps = UpdateCaps::new(root.path());
    assert_eq!(
        caps.settings("screen").unwrap().channel,
        UpdateChannel::Stable
    );
    caps.set_channel("screen", UpdateChannel::Dev).unwrap();
    assert_eq!(read_channel(root.path()).unwrap(), Channel::Dev);
    let settings = caps.settings("screen").unwrap();
    assert_eq!(
        (settings.channel, settings.current_version.as_str()),
        (UpdateChannel::Dev, VERSION)
    );
}

#[test]
fn a_missing_state_root_fails_with_the_kernels_code() {
    let root = tempfile::tempdir().unwrap();
    let gone = root.path().join("gone");
    let refused = UpdateCaps::new(&gone).set_channel("screen", UpdateChannel::Dev);
    assert_eq!(refused, Err(failed("update_io")));
}

#[test]
fn a_check_returns_the_newer_version_of_the_feed() {
    static URL: OnceLock<String> = OnceLock::new();
    URL.set(serve(
        "200 OK",
        r#"{"version":"999.0.0","notes":"new","platforms":{}}"#.to_owned(),
    ))
    .unwrap();
    let found = checked(|_| URL.get().unwrap().clone()).unwrap().unwrap();
    assert_eq!(found.version, "999.0.0");
    assert_eq!(found.current_version, VERSION);
    assert_eq!(found.notes.as_deref(), Some("new"));
}

#[test]
fn a_feed_naming_this_version_offers_nothing() {
    static URL: OnceLock<String> = OnceLock::new();
    URL.set(serve("200 OK", format!(r#"{{"version":"{VERSION}"}}"#)))
        .unwrap();
    assert_eq!(checked(|_| URL.get().unwrap().clone()), Ok(None));
}

#[test]
fn an_unreadable_or_missing_feed_fails() {
    static BAD: OnceLock<String> = OnceLock::new();
    static GONE: OnceLock<String> = OnceLock::new();
    BAD.set(serve("200 OK", r#"{"version":"soon"}"#.to_owned()))
        .unwrap();
    GONE.set(serve("404 Not Found", String::new())).unwrap();
    assert_eq!(
        checked(|_| BAD.get().unwrap().clone()),
        Err(failed("update_manifest_invalid"))
    );
    assert_eq!(
        checked(|_| GONE.get().unwrap().clone()),
        Err(failed("update_stable_not_published"))
    );
    assert_eq!(
        checked(|_| "http://updates.example/latest.json".to_owned()),
        Err(failed("update_url_refused"))
    );
}

/// The host carries out no update itself: it says it has no progress to report, takes an
/// install only for a version newer than its own and writes nothing for either order.
#[test]
fn update_orders_are_answered_for_the_app_to_carry_out() {
    let root = tempfile::tempdir().unwrap();
    let caps = UpdateCaps::new(root.path());
    assert_eq!(
        caps.progress("screen").unwrap().stage,
        sdk::generated::update::UpdateStage::Unavailable
    );
    assert_eq!(caps.install("screen", "999.0.0".to_owned()), Ok(()));
    assert_eq!(caps.restart("screen"), Ok(()));
    assert_eq!(caps.restart_engine("screen"), Ok(()));
    let refused = |version: &str| match caps.install("screen", version.to_owned()) {
        Err(Refusal::Failed { code }) => code,
        other => panic!("{version}: {other:?}"),
    };
    assert_eq!(refused("0.0.1"), "update_not_newer");
    assert_eq!(refused(VERSION), "update_not_newer");
    assert_eq!(refused(&"9".repeat(65)), "update_not_newer");
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
}

/// The Terminal command links to the terminal app beside the host, keeps a file the owner
/// put there, and is refused where the app's own files would vanish.
#[cfg(unix)]
#[test]
fn the_terminal_command_links_the_app_beside_the_host_and_keeps_the_owners_file() {
    use std::os::unix::fs::PermissionsExt;
    let beside = std::env::current_exe().unwrap();
    let root = tempfile::tempdir_in(beside.parent().unwrap()).unwrap();
    let root = root.path().canonicalize().unwrap();
    let app = root.join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["crazyagent-host", "crazyagent"] {
        std::fs::write(app.join(name), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(app.join(name), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let home = root.join("home");
    let link = |home: &std::path::Path, appimage| {
        super::link_terminal(
            Some(app.join("crazyagent-host")),
            Some(home.as_os_str().to_owned()),
            appimage,
        )
    };
    let made = link(&home, None).unwrap();
    assert_eq!(
        made,
        home.join(".local/bin/crazyagent").display().to_string()
    );
    assert_eq!(std::fs::read_link(&made).unwrap(), app.join("crazyagent"));
    assert_eq!(
        link(&home, Some("/tmp/mount".into())),
        Err(failed("update_link_cli_unserved"))
    );
    let owned = root.join("owned");
    std::fs::create_dir_all(owned.join(".local/bin")).unwrap();
    std::fs::write(owned.join(".local/bin/crazyagent"), "mine").unwrap();
    assert_eq!(link(&owned, None), Err(failed("update_link_cli_failed")));
    assert_eq!(
        std::fs::read_to_string(owned.join(".local/bin/crazyagent")).unwrap(),
        "mine"
    );
}
