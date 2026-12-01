use crate::peer_code::{PeerCode, check, check_release, release_requirement, team_id_valid};
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Command, Stdio};

const TEAM: &str = "ABCDE12345";

/// A listener in a fresh folder, as the engine's owner socket is one. Output: the folder,
/// kept alive, and the listener's path and handle.
fn listener() -> (tempfile::TempDir, std::path::PathBuf, UnixListener) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("owner.sock");
    let listener = UnixListener::bind(&path).unwrap();
    (folder, path, listener)
}

/// Connects an Apple-signed system program to the listener and accepts it. Input: the
/// socket path and listener. Output: the program and the engine's end.
fn apple_peer(
    path: &std::path::Path,
    listener: &UnixListener,
) -> (std::process::Child, UnixStream) {
    let child = Command::new("/usr/bin/nc")
        .arg("-U")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let (accepted, _) = listener.accept().unwrap();
    (child, accepted)
}

#[test]
fn a_dev_build_peer_fails_the_release_requirement() {
    let (_folder, path, listener) = listener();
    let client = std::thread::spawn(move || UnixStream::connect(path).unwrap());
    let (accepted, _) = listener.accept().unwrap();
    let _client = client.join().unwrap();
    let requirement = release_requirement(Some(TEAM)).unwrap();
    assert_eq!(check(accepted.as_fd(), &requirement), PeerCode::Invalid);
}

#[test]
fn an_apple_signed_peer_passes_anchor_apple() {
    let (_folder, path, listener) = listener();
    let (mut child, accepted) = apple_peer(&path, &listener);
    assert_eq!(check(accepted.as_fd(), "anchor apple"), PeerCode::Valid);
    let requirement = release_requirement(Some(TEAM)).unwrap();
    assert_eq!(
        check(accepted.as_fd(), &requirement),
        PeerCode::Invalid,
        "an Apple program is not the CrazyAgent app"
    );
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn a_peer_gone_before_the_check_is_not_valid() {
    let (_folder, path, listener) = listener();
    let (mut child, accepted) = apple_peer(&path, &listener);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_ne!(check(accepted.as_fd(), "anchor apple"), PeerCode::Valid);
}

#[test]
fn a_build_without_the_team_id_refuses_every_peer() {
    assert_eq!(release_requirement(None), None);
    assert_eq!(release_requirement(Some("")), None);
    let (_folder, path, listener) = listener();
    let (mut child, accepted) = apple_peer(&path, &listener);
    assert_eq!(check_release(accepted.as_fd(), None), PeerCode::Invalid);
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn the_release_requirement_names_the_app_the_developer_id_leaf_and_the_team() {
    assert_eq!(
        release_requirement(Some(TEAM)).as_deref(),
        Some(
            "anchor apple generic and identifier \"dev.crazyagent.desktop\" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"ABCDE12345\""
        )
    );
}

#[test]
fn only_ten_upper_letters_or_digits_are_a_team_id() {
    assert!(team_id_valid(TEAM));
    for bad in [
        "",
        "ABCDE1234",
        "ABCDE123456",
        "abcde12345",
        "ABCDE 1234",
        "ABCDE\"1234",
        "ABCDÉ12345",
    ] {
        assert!(!team_id_valid(bad), "{bad}");
    }
}
