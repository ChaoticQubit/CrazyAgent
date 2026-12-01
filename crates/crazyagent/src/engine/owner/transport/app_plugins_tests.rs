use super::{APP_PLUGINS_CODES, Action, AdvancedAnswer, parse};
use kernel_plugin_host::usage::TurnOff;
use std::path::PathBuf;

fn code<T: std::fmt::Debug>(result: Result<T, crate::engine::EngineError>) -> String {
    result.unwrap_err().0
}

fn folder() -> String {
    if cfg!(windows) {
        r"C:\\Users\\owner\\acme".into()
    } else {
        "/Users/owner/acme".into()
    }
}

/// Each action reads from its JSON shape; a turn off may carry a one-time choice of what
/// happens to runs holding the plugin, and without one it follows the owner's setting.
#[test]
fn every_action_reads_from_its_json_shape() {
    let folder = folder();
    let cases = [
        (r#"{"kind":"list"}"#.to_string(), Action::List {}),
        (
            format!(r#"{{"kind":"preview","folder":"{folder}"}}"#),
            Action::Preview {
                folder: PathBuf::from(folder.replace(r"\\", r"\")),
            },
        ),
        (
            format!(r#"{{"kind":"add","folder":"{folder}","sha256":"ab","replace":false}}"#),
            Action::Add {
                folder: PathBuf::from(folder.replace(r"\\", r"\")),
                sha256: "ab".into(),
                replace: false,
            },
        ),
        (
            r#"{"kind":"set_enabled","name":"acme","enabled":false,"when_off":"stop_runs"}"#
                .to_string(),
            Action::SetEnabled {
                name: "acme".into(),
                enabled: false,
                when_off: Some(TurnOff::StopRuns),
            },
        ),
        (
            r#"{"kind":"set_enabled","name":"acme","enabled":false}"#.to_string(),
            Action::SetEnabled {
                name: "acme".into(),
                enabled: false,
                when_off: None,
            },
        ),
        (
            r#"{"kind":"users","name":"acme"}"#.to_string(),
            Action::Users {
                name: "acme".into(),
            },
        ),
        (
            r#"{"kind":"set_when_off","when_off":"stop_runs"}"#.to_string(),
            Action::SetWhenOff {
                when_off: TurnOff::StopRuns,
            },
        ),
    ];
    for (action, expected) in cases {
        let body = format!(r#"{{"app_plugins":{action},"secret_present":false}}"#);
        assert_eq!(
            parse(body.as_bytes()).unwrap(),
            (expected, false),
            "{action}"
        );
    }
}

/// A key frame is announced by `set_key` and by nothing else, and `set_key` must
/// announce it.
#[test]
fn only_set_key_announces_a_key_frame() {
    let set_key = r#"{"app_plugins":{"kind":"set_key","name":"acme","secret":"api_key"},"secret_present":true}"#;
    assert!(parse(set_key.as_bytes()).unwrap().1);
    for body in [
        r#"{"app_plugins":{"kind":"set_key","name":"acme","secret":"api_key"},"secret_present":false}"#,
        r#"{"app_plugins":{"kind":"list"},"secret_present":true}"#,
    ] {
        assert_eq!(code(parse(body.as_bytes())), "app_plugin_request_invalid");
    }
}

/// Empty or long names, an empty or long account, a relative folder, an unknown field and
/// an unknown action are refused before the engine runs anything; an oversized body is
/// refused for its size.
#[test]
fn bad_requests_are_refused_before_anything_runs() {
    let long = "a".repeat(65);
    let account = "a".repeat(129);
    let bodies = [
        r#"{"kind":"review","name":""}"#.to_string(),
        format!(r#"{{"kind":"remove","name":"{long}"}}"#),
        format!(r#"{{"kind":"bind_account","name":"acme","secret":"k","account":"{account}"}}"#),
        r#"{"kind":"bind_account","name":"acme","secret":"k","account":""}"#.to_string(),
        r#"{"kind":"preview","folder":"relative/acme"}"#.to_string(),
        r#"{"kind":"add","folder":"acme","sha256":"ab","replace":true}"#.to_string(),
        r#"{"kind":"list","extra":1}"#.to_string(),
        r#"{"kind":"search"}"#.to_string(),
        r#"{"kind":"set_when_off"}"#.to_string(),
        r#"{"kind":"set_when_off","when_off":"later"}"#.to_string(),
    ];
    for action in bodies {
        let body = format!(r#"{{"app_plugins":{action},"secret_present":false}}"#);
        assert_eq!(
            code(parse(body.as_bytes())),
            "app_plugin_request_invalid",
            "{action}"
        );
    }
    let huge = vec![b' '; crate::protocol::FRAME_BYTES_MAX + 1];
    assert_eq!(code(parse(&huge)), "app_plugin_request_bounds");
}

/// Every refusal this protocol's own code can answer is listed for the clients.
#[test]
fn the_protocol_refusals_are_listed_for_the_clients() {
    for listed in [
        "app_plugin_request_invalid",
        "app_plugin_request_bounds",
        "app_plugin_key_invalid",
        "app_plugin_outcome_unknown",
        "app_plugins_readonly",
        "app_plugin_essential",
        "app_plugin_past_cap",
        "app_plugin_port_handed_out",
        "app_plugin_setting_unavailable",
        "app_plugin_setting_unreadable",
        "app_plugin_setting_unsafe",
    ] {
        assert!(APP_PLUGINS_CODES.contains(&listed), "{listed}");
    }
    let mut sorted = APP_PLUGINS_CODES.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted, APP_PLUGINS_CODES);
}

const NONCE_HEX: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const SIG_HEX: &str = "3046022100c8a92c16e5d5183bdb30fbeb5773091f41cc592d72ea258cd40efe4c77fde4a2022100958df78b4cb6af3cb55a0db5bc54095d83e8136849857b331245908f0f851f8b";
const KEY_HEX: &str = "047227695ed107ff4c100fed67b7b91014afdb23f126dcf3c8e4a67a59997bbdf7b47cfb47a485d491b34f8ed040bc6bfd99374d8975b1a801cf2532dbbfab9871";

/// Reads one App plugins body with the secret frame announced or not. Inputs: the action
/// JSON and the announcement. Output: the parsed action and announcement, or the code.
fn advanced(action: &str, secret_present: bool) -> Result<(Action, bool), String> {
    let body = format!(r#"{{"app_plugins":{action},"secret_present":{secret_present}}}"#);
    parse(body.as_bytes()).map_err(|error| error.0)
}

/// The challenge, turning off, and each answer kind of turning on read from their JSON
/// shapes; only the credentials answer announces a secret frame.
#[test]
fn the_advanced_actions_read_from_their_json_shapes() {
    assert_eq!(
        advanced(r#"{"kind":"advanced_challenge"}"#, false),
        Ok((Action::AdvancedChallenge {}, false))
    );
    assert_eq!(
        advanced(r#"{"kind":"set_advanced","on":false}"#, false),
        Ok((
            Action::SetAdvanced {
                on: false,
                nonce: None,
                answer: None
            },
            false
        ))
    );
    let on = |answer: &str| {
        format!(r#"{{"kind":"set_advanced","on":true,"nonce":"{NONCE_HEX}","answer":{answer}}}"#)
    };
    let cases = [
        (
            on(&format!(
                r#"{{"kind":"signature","sig":"{SIG_HEX}","public_key":"{KEY_HEX}"}}"#
            )),
            false,
            AdvancedAnswer::Signature {
                sig: SIG_HEX.into(),
                public_key: Some(KEY_HEX.into()),
            },
        ),
        (
            on(&format!(r#"{{"kind":"signature","sig":"{SIG_HEX}"}}"#)),
            false,
            AdvancedAnswer::Signature {
                sig: SIG_HEX.into(),
                public_key: None,
            },
        ),
        (
            on(r#"{"kind":"credentials"}"#),
            true,
            AdvancedAnswer::Credentials {},
        ),
        (on(r#"{"kind":"polkit"}"#), false, AdvancedAnswer::Polkit {}),
        (
            on(r#"{"kind":"cancelled"}"#),
            false,
            AdvancedAnswer::Cancelled {},
        ),
    ];
    for (action, secret_present, answer) in cases {
        assert_eq!(
            advanced(&action, secret_present),
            Ok((
                Action::SetAdvanced {
                    on: true,
                    nonce: Some(NONCE_HEX.into()),
                    answer: Some(answer)
                },
                secret_present
            )),
            "{action}"
        );
    }
}

/// Turning on without a nonce or an answer, a nonce that is not 32 bytes of lowercase hex,
/// turning off with an answer, a signature or key of the wrong shape, and a secret frame
/// announced by anything but a credentials answer are refused before anything runs.
#[test]
fn bad_advanced_requests_are_refused_before_anything_runs() {
    let polkit = r#"{"kind":"polkit"}"#;
    let long_sig = "ab".repeat(129);
    let cases = [
        (r#"{"kind":"set_advanced","on":true}"#.to_string(), false),
        (
            format!(r#"{{"kind":"set_advanced","on":true,"answer":{polkit}}}"#),
            false,
        ),
        (
            format!(r#"{{"kind":"set_advanced","on":true,"nonce":"{NONCE_HEX}"}}"#),
            false,
        ),
        (
            format!(
                r#"{{"kind":"set_advanced","on":true,"nonce":"{}","answer":{polkit}}}"#,
                &NONCE_HEX[..62]
            ),
            false,
        ),
        (
            format!(
                r#"{{"kind":"set_advanced","on":true,"nonce":"{}","answer":{polkit}}}"#,
                NONCE_HEX.to_uppercase().replace('1', "A")
            ),
            false,
        ),
        (
            format!(
                r#"{{"kind":"set_advanced","on":false,"nonce":"{NONCE_HEX}","answer":{polkit}}}"#
            ),
            false,
        ),
        (
            format!(
                r#"{{"kind":"set_advanced","on":true,"nonce":"{NONCE_HEX}","answer":{{"kind":"signature","sig":""}}}}"#
            ),
            false,
        ),
        (
            format!(
                r#"{{"kind":"set_advanced","on":true,"nonce":"{NONCE_HEX}","answer":{{"kind":"signature","sig":"{long_sig}"}}}}"#
            ),
            false,
        ),
        (
            format!(
                r#"{{"kind":"set_advanced","on":true,"nonce":"{NONCE_HEX}","answer":{{"kind":"signature","sig":"{SIG_HEX}","public_key":"{}"}}}}"#,
                &KEY_HEX[..128]
            ),
            false,
        ),
        (
            format!(
                r#"{{"kind":"set_advanced","on":true,"nonce":"{NONCE_HEX}","answer":{{"kind":"credentials"}}}}"#
            ),
            false,
        ),
        (
            format!(
                r#"{{"kind":"set_advanced","on":true,"nonce":"{NONCE_HEX}","answer":{polkit}}}"#
            ),
            true,
        ),
        (r#"{"kind":"advanced_challenge"}"#.to_string(), true),
        (
            r#"{"kind":"advanced_challenge","extra":1}"#.to_string(),
            false,
        ),
    ];
    for (action, secret_present) in cases {
        assert_eq!(
            advanced(&action, secret_present),
            Err("app_plugin_request_invalid".to_owned()),
            "{action} {secret_present}"
        );
    }
}

/// A client that is not the signed release app, as this test binary is not, is refused
/// the challenge on macOS, so a dev build cannot turn Advanced on.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_dev_build_peer_is_refused_the_challenge() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("owner.sock");
    let listener = crate::ipc::owner_listener(&path, 1).unwrap();
    let client = crate::ipc::owner_connect(&path).await.unwrap();
    let accepted = crate::ipc::owner_accept(&listener).await.unwrap();
    assert_eq!(
        code(super::signed_peer(&accepted)),
        "plugin_owner_proof_unsigned_client"
    );
    assert!(APP_PLUGINS_CODES.contains(&"plugin_owner_proof_unsigned_client"));
    drop(client);
}

/// On Linux the challenge binds to the client's uid, pid and process start, so a reused
/// pid is another peer.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_linux_peer_is_its_uid_pid_and_process_start() {
    use std::os::unix::fs::MetadataExt;
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("owner.sock");
    let listener = crate::ipc::owner_listener(&path, 1).unwrap();
    let client = crate::ipc::owner_connect(&path).await.unwrap();
    let accepted = crate::ipc::owner_accept(&listener).await.unwrap();
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    let (_, after) = stat.rsplit_once(')').unwrap();
    let start: u64 = after.split_whitespace().nth(19).unwrap().parse().unwrap();
    let uid = std::fs::metadata("/proc/self").unwrap().uid();
    assert_eq!(
        super::peer_of(&accepted).unwrap(),
        kernel_security::owner_proof::Peer::new(uid, std::process::id(), start)
    );
    drop(client);
}

/// An App plugins change holds the owner barrier until storage answers it, so a revocation
/// sent while the change waits on storage waits for it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revocation_waits_for_an_app_plugin_change_in_flight() {
    use super::super::barrier_tests::{revocation, storage_settled};
    use super::super::usage_tests::{IN_FLIGHT, Usage, busy_storage, hold_storage};
    use crate::engine::owner::OwnerClientKind;
    use std::time::Duration;
    let settled = Duration::from_secs(60);
    let _disk = busy_storage().await;
    let owner = Usage::start_waiting(30_000).await;
    let runtime = owner.runtime();
    let release = hold_storage(&runtime.engine.storage.sender);
    let mut changed = Box::pin(owner.client.app_plugin_set_enabled(
        "held-plugin".into(),
        false,
        None,
    ));
    assert!(
        tokio::time::timeout(IN_FLIGHT, &mut changed).await.is_err(),
        "the change waits behind the busy storage"
    );
    assert!(
        runtime.engine.owner_egress.try_write().is_err(),
        "the change holds the owner barrier while it waits"
    );
    let control = revocation(runtime, OwnerClientKind::Tui, "revoke-during-app-plugin");
    let mut revoke = Box::pin(runtime.control(control.clone()));
    assert!(
        tokio::time::timeout(IN_FLIGHT, &mut revoke).await.is_err(),
        "a revocation waits for the change already in flight"
    );
    release.send(()).unwrap();
    let _ = tokio::time::timeout(settled, changed).await.unwrap();
    let revoked = match tokio::time::timeout(settled, revoke).await.unwrap() {
        Ok(reply) => reply,
        Err(error) => {
            assert_eq!(error.0, "access_change_pending");
            storage_settled(&owner).await;
            runtime.reconcile_control(control).await.unwrap().unwrap()
        }
    };
    assert!(
        !revoked.active,
        "the revocation committed once the change was answered"
    );
    assert!(
        !runtime
            .active_kinds()
            .unwrap()
            .contains(&OwnerClientKind::Tui),
        "the owner state holds the TUI client revoked"
    );
    assert!(
        owner.client.app_plugins().await.is_err(),
        "the revoked client is refused"
    );
    owner.stop().await;
}
