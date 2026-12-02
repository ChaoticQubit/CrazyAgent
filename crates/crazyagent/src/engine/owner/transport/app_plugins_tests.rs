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
/// turning off with an answer, a signature answer, which no system takes, and a secret
/// frame announced by anything but a credentials answer are refused before anything runs.
#[test]
fn bad_advanced_requests_are_refused_before_anything_runs() {
    let polkit = r#"{"kind":"polkit"}"#;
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
                r#"{{"kind":"set_advanced","on":true,"nonce":"{NONCE_HEX}","answer":{{"kind":"signature","sig":"3045"}}}}"#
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
/// the challenge on macOS by the system gate, through the whole request path, so a dev
/// build cannot turn Advanced on.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dev_build_peer_is_refused_the_challenge() {
    let usage = super::super::usage_tests::Usage::start().await;
    let refused = served(
        &usage,
        &super::OwnerGate::system(),
        Action::AdvancedChallenge {},
        None,
    )
    .await;
    assert_eq!(code(refused), "plugin_owner_proof_unsigned_client");
    assert!(APP_PLUGINS_CODES.contains(&"plugin_owner_proof_unsigned_client"));
    usage.stop().await;
}

/// A check that outlasts its wait is refused as a timeout at once, without waiting for
/// the check to return; a check that panics is an unknown outcome.
#[tokio::test]
async fn a_slow_verify_times_out_and_refuses() {
    use kernel_security::owner_proof::Refusal;
    use std::time::{Duration, Instant};
    let started = Instant::now();
    let slow = super::bounded(Duration::from_millis(50), || {
        std::thread::sleep(Duration::from_secs(2));
        Ok::<(), Refusal>(())
    })
    .await;
    assert_eq!(code(slow), "plugin_owner_proof_timeout");
    assert!(started.elapsed() < Duration::from_secs(1));
    let refused = super::bounded(Duration::from_secs(5), || Err::<(), _>(Refusal::Refused)).await;
    assert_eq!(code(refused), "plugin_owner_proof_refused");
    let panicked = super::bounded(Duration::from_secs(5), || -> Result<(), Refusal> {
        panic!("a check panicked")
    })
    .await;
    assert_eq!(code(panicked), "app_plugin_outcome_unknown");
}

#[cfg(unix)]
const CANARY: &str = "pw-canary-7f3a9c2e51-row";
#[cfg(unix)]
const CANARY_CHILD: &str = "CRAZYAGENT_PW_CANARY_CHILD";

/// A verifier that refuses the canary password. Inputs: as the owner check. Output:
/// refused.
#[cfg(unix)]
fn wrong_verifier(
    _: kernel_security::owner_proof::Peer,
    _: &[u8; kernel_security::owner_proof::NONCE_BYTES],
    _: kernel_security::owner_proof::Response<'_>,
) -> Result<kernel_security::owner_proof::Proof, kernel_security::owner_proof::Refusal> {
    Err(kernel_security::owner_proof::Refusal::Refused)
}

/// A verifier that accepts the canary password. Inputs: as the owner check. Output: a
/// proof.
#[cfg(unix)]
fn right_verifier(
    _: kernel_security::owner_proof::Peer,
    _: &[u8; kernel_security::owner_proof::NONCE_BYTES],
    _: kernel_security::owner_proof::Response<'_>,
) -> Result<kernel_security::owner_proof::Proof, kernel_security::owner_proof::Refusal> {
    Ok(kernel_security::owner_proof::Proof::for_rows())
}

/// A verifier that panics while the canary password is in its hands. Inputs: as the owner
/// check. Output: none, it panics.
#[cfg(unix)]
fn panicking_verifier(
    _: kernel_security::owner_proof::Peer,
    _: &[u8; kernel_security::owner_proof::NONCE_BYTES],
    response: kernel_security::owner_proof::Response<'_>,
) -> Result<kernel_security::owner_proof::Proof, kernel_security::owner_proof::Refusal> {
    let _held = response;
    panic!("the owner check panicked")
}

/// The child half of the canary row: answers with the canary password through a wrong, a
/// right and a panicking check, and prints every outcome, so the parent can search all
/// the child wrote. Runs only when the parent starts it.
#[cfg(unix)]
#[tokio::test]
async fn canary_child_answers_with_the_canary_password() {
    if std::env::var_os(CANARY_CHILD).is_none() {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("owner.sock");
    let listener = crate::ipc::owner_listener(&path, 1).unwrap();
    let client = crate::ipc::owner_connect(&path).await.unwrap();
    let accepted = crate::ipc::owner_accept(&listener).await.unwrap();
    let verifiers: [(&str, super::Verifier); 3] = [
        ("wrong", wrong_verifier),
        ("right", right_verifier),
        ("panicking", panicking_verifier),
    ];
    for (label, verifier) in verifiers {
        let frame = kernel_security::secret::Zeroizing::new(CANARY.as_bytes().to_vec());
        let gate = super::OwnerGate::fake(any_peer, fixed_challenge, no_cancel, verifier);
        let outcome = super::advanced_answer(
            &accepted,
            NONCE_HEX,
            &AdvancedAnswer::Credentials {},
            Some(frame),
            &gate,
        )
        .await;
        println!("{label} outcome {outcome:?}");
        if let Err(error) = &outcome {
            println!("{label} error {} {error:?}", error.0);
        }
    }
    println!("canary child done");
    drop(client);
}

/// The password never reaches a log line, an error text or a panic message: a child runs
/// a wrong, a right and a panicking check with a canary password, and nothing it wrote
/// to its output or errors holds the canary. The Advanced command and its event carry
/// only the proof, which holds no bytes.
#[cfg(unix)]
#[test]
fn a_password_never_reaches_a_log_an_error_or_an_event() {
    let output = kernel_processes::spawn_gate::output(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "engine::owner::transport::app_plugins::tests::canary_child_answers_with_the_canary_password",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CANARY_CHILD, "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped()),
    )
    .unwrap();
    let written = [output.stdout, output.stderr].concat();
    let text = String::from_utf8_lossy(&written);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("canary child done"), "{text}");
    assert!(text.contains("wrong outcome Err"), "{text}");
    assert!(text.contains("right outcome Ok"), "{text}");
    assert!(text.contains("panicking outcome Err"), "{text}");
    assert!(
        !written
            .windows(CANARY.len())
            .any(|window| window == CANARY.as_bytes()),
        "the canary reached the child's output"
    );
}

/// A Windows packed credential buffer: UTF-16 text with NULs, offsets and bytes that are
/// not UTF-8, as CredUI returns it.
const PACKED: [u8; 12] = [
    0x01, 0x00, 0x00, 0x00, 0xff, 0xfe, 0x61, 0x00, 0x00, 0xd8, 0x0d, 0x0a,
];

/// A verifier that passes only the packed buffer, byte for byte. Inputs: as the owner
/// check. Output: a proof for those bytes, refused for any other answer.
fn packed_verifier(
    _: kernel_security::owner_proof::Peer,
    _: &[u8; kernel_security::owner_proof::NONCE_BYTES],
    response: kernel_security::owner_proof::Response<'_>,
) -> Result<kernel_security::owner_proof::Proof, kernel_security::owner_proof::Refusal> {
    match response {
        kernel_security::owner_proof::Response::Credentials(bytes) if *bytes == PACKED => {
            Ok(kernel_security::owner_proof::Proof::for_rows())
        }
        _ => Err(kernel_security::owner_proof::Refusal::Refused),
    }
}

/// A connected owner socket pair in a fresh folder. Output: the folder, kept alive, the
/// client end and the engine's end.
async fn owner_pair() -> (tempfile::TempDir, crate::ipc::Stream, crate::ipc::Stream) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("owner.sock");
    let listener = crate::ipc::owner_listener(&path, 1).unwrap();
    let client = crate::ipc::owner_connect(&path).await.unwrap();
    let accepted = crate::ipc::owner_accept(&listener).await.unwrap();
    (folder, client, accepted)
}

/// A credentials answer's frame is read as raw bytes, so a Windows packed buffer with NULs
/// and bytes that are not UTF-8 reaches the owner check byte for byte; the system's own
/// check screens it.
#[tokio::test]
async fn a_packed_credentials_frame_reaches_the_check_byte_for_byte() {
    use tokio::io::AsyncWriteExt;
    let (_folder, mut client, mut accepted) = owner_pair().await;
    let mut framed = (PACKED.len() as u32).to_be_bytes().to_vec();
    framed.extend_from_slice(&PACKED);
    let (written, frame) = tokio::join!(
        client.write_all(&framed),
        super::receive_answer(&mut accepted)
    );
    written.unwrap();
    let frame = frame.unwrap();
    assert_eq!(*frame, PACKED);
    let gate = super::OwnerGate::fake(any_peer, fixed_challenge, no_cancel, packed_verifier);
    let proof = super::advanced_answer(
        &accepted,
        NONCE_HEX,
        &AdvancedAnswer::Credentials {},
        Some(frame),
        &gate,
    )
    .await;
    assert!(proof.is_ok(), "{proof:?}");
}

/// A credentials frame longer than the answer bound is refused on its length alone, before
/// any of its bytes are read or checked.
#[tokio::test]
async fn an_oversized_credentials_frame_is_refused_before_any_check() {
    use tokio::io::AsyncWriteExt;
    let (_folder, mut client, mut accepted) = owner_pair().await;
    let size = super::ANSWER_BYTES_MAX + 1;
    client
        .write_all(&(size as u32).to_be_bytes())
        .await
        .unwrap();
    assert_eq!(
        code(super::receive_answer(&mut accepted).await),
        "app_plugin_request_bounds"
    );
}

static EMPTY_FRAME_CHECKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// An owner check that counts its calls and refuses, standing in for the one whose wrong
/// answers feed the backoff. Output: always the refusal.
fn counted_verifier(
    _: kernel_security::owner_proof::Peer,
    _: &[u8; kernel_security::owner_proof::NONCE_BYTES],
    _: kernel_security::owner_proof::Response<'_>,
) -> Result<kernel_security::owner_proof::Proof, kernel_security::owner_proof::Refusal> {
    EMPTY_FRAME_CHECKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Err(kernel_security::owner_proof::Refusal::Refused)
}

/// An empty credentials frame is refused as an invalid request before any owner check
/// runs, so it never counts toward the backoff; only a real wrong password does.
#[tokio::test]
async fn an_empty_credentials_frame_is_refused_before_any_check() {
    use tokio::io::AsyncWriteExt;
    let (_folder, mut client, mut accepted) = owner_pair().await;
    let empty = 0u32.to_be_bytes();
    let gate = super::OwnerGate::fake(any_peer, fixed_challenge, no_cancel, counted_verifier);
    let (written, refused) = tokio::join!(
        client.write_all(&empty),
        super::answer_proof(
            &mut accepted,
            NONCE_HEX,
            &AdvancedAnswer::Credentials {},
            &gate,
        )
    );
    written.unwrap();
    assert_eq!(code(refused), "app_plugin_request_invalid");
    assert_eq!(
        EMPTY_FRAME_CHECKS.load(std::sync::atomic::Ordering::SeqCst),
        0
    );
}

/// A peer that announces an oversized credentials frame, keeps writing and never reads
/// cannot hold the engine: the request is refused within the frame wait and the reply wait,
/// and once the engine lets the stream go the peer's writes fail.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_peer_that_never_reads_an_oversized_answer_cannot_hold_the_engine() {
    use super::super::usage_tests::{Usage, small_buffers};
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;
    let usage = Usage::start_waiting(1_000).await;
    let runtime = usage.runtime();
    let packet = usage.packet();
    let admission = runtime.authority.authenticate(&packet).unwrap();
    let (mut server, mut client) = small_buffers();
    let body = serde_json::to_vec(&super::Envelope {
        app_plugins: Action::SetAdvanced {
            on: true,
            nonce: Some(NONCE_HEX.into()),
            answer: Some(AdvancedAnswer::Credentials {}),
        },
        secret_present: true,
    })
    .unwrap();
    let writer = tokio::spawn(async move {
        let size = (super::ANSWER_BYTES_MAX + 1) as u32;
        client.write_all(&size.to_be_bytes()).await.unwrap();
        let chunk = [0x41_u8; 1024];
        while client.write_all(&chunk).await.is_ok() {}
    });
    let bound = Duration::from_secs(5) + runtime.engine.timeout + Duration::from_secs(2);
    let gate = super::OwnerGate::system();
    let served = tokio::time::timeout(
        bound,
        super::serve(
            &mut server,
            &runtime.engine,
            &runtime.authority,
            &packet,
            &admission,
            &body,
            &gate,
        ),
    )
    .await;
    assert!(
        matches!(served, Ok(Ok(()))),
        "serve returns, with its reply written, while the peer writes on: {served:?}"
    );
    drop(server);
    assert!(
        tokio::time::timeout(Duration::from_secs(5), writer)
            .await
            .is_ok(),
        "the peer's writes fail once the engine lets the stream go"
    );
    usage.stop().await;
}

/// A credentials answer whose frame holds NUL bytes is routed past the key check to the raw
/// answer read, through the whole request path: on macOS the unsigned test binary is then
/// refused as unsigned, never as an invalid key.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_credentials_frame_with_nul_bytes_is_routed_past_the_key_check() {
    use super::super::usage_tests::Usage;
    use tokio::io::AsyncWriteExt;
    let usage = Usage::start().await;
    let runtime = usage.runtime();
    let packet = usage.packet();
    let admission = runtime.authority.authenticate(&packet).unwrap();
    let (_folder, mut client, mut accepted) = owner_pair().await;
    let body = serde_json::to_vec(&super::Envelope {
        app_plugins: Action::SetAdvanced {
            on: true,
            nonce: Some(NONCE_HEX.into()),
            answer: Some(AdvancedAnswer::Credentials {}),
        },
        secret_present: true,
    })
    .unwrap();
    let mut framed = (PACKED.len() as u32).to_be_bytes().to_vec();
    framed.extend_from_slice(&PACKED);
    let gate = super::OwnerGate::system();
    let (written, served) = tokio::join!(
        client.write_all(&framed),
        super::serve(
            &mut accepted,
            &runtime.engine,
            &runtime.authority,
            &packet,
            &admission,
            &body,
            &gate,
        )
    );
    written.unwrap();
    served.unwrap();
    let reply = crate::engine::read_frame(&mut client).await.unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&reply[4..]).unwrap();
    assert_eq!(reply["code"], "plugin_owner_proof_unsigned_client");
    usage.stop().await;
}

/// On Windows a real packed buffer for the runner account with a wrong password goes
/// through the answer read and the system's logon check, and is refused as a failed check,
/// never as an invalid key. The password is random and never printed.
#[cfg(windows)]
#[ignore = "farm only: a real logon check of the runner account with a wrong password"]
#[tokio::test]
async fn a_real_packed_wrong_password_is_refused_by_the_system_check() {
    use tokio::io::AsyncWriteExt;
    let (_folder, mut client, mut accepted) = owner_pair().await;
    let peer = super::peer_of(&accepted).unwrap();
    let challenge = kernel_security::owner_proof::challenge(peer).unwrap();
    let mut wrong = zeroize::Zeroizing::new([0u8; 16]);
    getrandom::fill(&mut *wrong).unwrap();
    let account = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap(),
        std::env::var("USERNAME").unwrap()
    );
    let packed = crazyagent_win_sandbox::pack_for_rows(&account, &super::hex(&*wrong));
    let mut framed = zeroize::Zeroizing::new((packed.len() as u32).to_be_bytes().to_vec());
    framed.extend_from_slice(&packed);
    let nonce = super::hex(&challenge.nonce);
    let gate = super::OwnerGate::system();
    let (written, refused) = tokio::join!(
        client.write_all(&framed),
        super::answer_proof(
            &mut accepted,
            &nonce,
            &AdvancedAnswer::Credentials {},
            &gate,
        )
    );
    written.unwrap();
    let refused = code(refused);
    println!("the system check refused with {refused}");
    assert_eq!(refused, "plugin_owner_proof_refused");
}

/// The packer of real credential buffers is test code alone: no source outside tests
/// calls it.
#[test]
fn only_tests_pack_credentials() {
    let sources = crate::security_caps::tests::crate_sources();
    let outside: Vec<_> = sources
        .iter()
        .filter(|(_, test, text)| !*test && text.contains("pack_for_rows("))
        .map(|(path, _, _)| path)
        .collect();
    assert!(outside.is_empty(), "{outside:?}");
    assert!(
        sources
            .iter()
            .any(|(_, test, text)| *test && text.contains("pack_for_rows("))
    );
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

/// The nonce every fake challenge hands out, as hex on the wire.
const GATE_NONCE: [u8; kernel_security::owner_proof::NONCE_BYTES] =
    [0x22; kernel_security::owner_proof::NONCE_BYTES];

/// A peer gate that admits this unsigned test binary. Output: Ok.
fn any_peer(_: &crate::ipc::Stream) -> Result<(), crate::engine::EngineError> {
    Ok(())
}

/// A challenge that opens no slot and always hands out [`GATE_NONCE`]. Output: the
/// challenge.
fn fixed_challenge(
    _: kernel_security::owner_proof::Peer,
) -> Result<kernel_security::owner_proof::Challenge, kernel_security::owner_proof::Refusal> {
    Ok(kernel_security::owner_proof::Challenge {
        nonce: GATE_NONCE,
        expires: std::time::Instant::now() + std::time::Duration::from_secs(60),
    })
}

/// A cancel with no slot behind it. Output: Ok.
fn no_cancel(
    _: kernel_security::owner_proof::Peer,
    _: &[u8; kernel_security::owner_proof::NONCE_BYTES],
) -> Result<(), kernel_security::owner_proof::Refusal> {
    Ok(())
}

#[cfg(unix)]
static CANCELLED_NONCE: std::sync::Mutex<Option<[u8; kernel_security::owner_proof::NONCE_BYTES]>> =
    std::sync::Mutex::new(None);

/// A cancel that records the nonce it was given. Output: Ok.
#[cfg(unix)]
fn recorded_cancel(
    _: kernel_security::owner_proof::Peer,
    nonce: &[u8; kernel_security::owner_proof::NONCE_BYTES],
) -> Result<(), kernel_security::owner_proof::Refusal> {
    *CANCELLED_NONCE.lock().unwrap() = Some(*nonce);
    Ok(())
}

/// Sends one App plugins request over an owner socket pair exactly as the owner client
/// does, and serves it the way the transport does: the handshake and the request frame are
/// read first, then `serve` runs with the given gate. Inputs: the engine, the gate, the
/// action and the answer frame. Output: the reply, or the refusal's code.
#[cfg(unix)]
async fn served(
    usage: &super::super::usage_tests::Usage,
    gate: &super::OwnerGate,
    action: Action,
    frame: Option<zeroize::Zeroizing<Vec<u8>>>,
) -> Result<super::Reply, crate::engine::EngineError> {
    use tokio::io::AsyncReadExt;
    let runtime = usage.runtime();
    let packet = usage.packet();
    let admission = runtime.authority.authenticate(&packet).unwrap();
    let (_folder, mut client, mut accepted) = owner_pair().await;
    let engine_side = async {
        let mut handshake = [0u8; 37];
        accepted.read_exact(&mut handshake).await.unwrap();
        let request = crate::engine::read_frame(&mut accepted).await.unwrap();
        super::serve(
            &mut accepted,
            &runtime.engine,
            &runtime.authority,
            &handshake,
            &admission,
            &request[4..],
            gate,
        )
        .await
    };
    let (reply, served) = tokio::join!(
        super::exchange_on(&mut client, &packet, action, frame),
        engine_side
    );
    served.unwrap();
    reply
}

/// The page a reply carries. Input: the reply. Output: the page.
#[cfg(unix)]
fn page_of(reply: Result<super::Reply, crate::engine::EngineError>) -> super::AppPluginsPage {
    match reply.unwrap() {
        super::Reply::Plugins { page } => *page,
        other => panic!("{other:?}"),
    }
}

/// The client asks for a challenge, answers it with the owner's credentials and, once the
/// check passes, the page shows Advanced on; turning it off needs no prompt.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_round_trip_turns_advanced_on_and_off_needs_no_prompt() {
    let usage = super::super::usage_tests::Usage::start().await;
    let pass = super::OwnerGate::fake(any_peer, fixed_challenge, no_cancel, right_verifier);
    assert!(!page_of(served(&usage, &pass, Action::List {}, None).await).advanced);
    let challenge = served(&usage, &pass, Action::AdvancedChallenge {}, None)
        .await
        .unwrap();
    let super::Reply::Challenge { nonce, .. } = challenge else {
        panic!("{challenge:?}")
    };
    assert_eq!(
        nonce,
        "22".repeat(kernel_security::owner_proof::NONCE_BYTES)
    );
    let (action, frame) = super::answer_request(
        nonce,
        super::OwnerAnswer::Credentials(zeroize::Zeroizing::new(b"owner-row".to_vec())),
    );
    assert!(page_of(served(&usage, &pass, action, frame).await).advanced);
    let off = Action::SetAdvanced {
        on: false,
        nonce: None,
        answer: None,
    };
    let none = super::OwnerGate::system();
    assert!(!page_of(served(&usage, &none, off, None).await).advanced);
    usage.stop().await;
}

/// Credentials the check refuses come back as the refusal, and Advanced stays off.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_credentials_leave_advanced_off() {
    let usage = super::super::usage_tests::Usage::start().await;
    let refuse = super::OwnerGate::fake(any_peer, fixed_challenge, no_cancel, wrong_verifier);
    let (action, frame) = super::answer_request(
        "22".repeat(kernel_security::owner_proof::NONCE_BYTES),
        super::OwnerAnswer::Credentials(zeroize::Zeroizing::new(b"owner-row".to_vec())),
    );
    assert_eq!(
        code(served(&usage, &refuse, action, frame).await),
        "plugin_owner_proof_refused"
    );
    assert!(!page_of(served(&usage, &refuse, Action::List {}, None).await).advanced);
    usage.stop().await;
}

/// A cancelled prompt cancels its own challenge, by its nonce, and is refused.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_answer_cancels_its_own_challenge() {
    let usage = super::super::usage_tests::Usage::start().await;
    let gate = super::OwnerGate::fake(any_peer, fixed_challenge, recorded_cancel, right_verifier);
    let (action, frame) = super::answer_request(
        "22".repeat(kernel_security::owner_proof::NONCE_BYTES),
        super::OwnerAnswer::Cancelled,
    );
    assert!(frame.is_none());
    assert_eq!(
        code(served(&usage, &gate, action, frame).await),
        "plugin_owner_proof_refused"
    );
    assert_eq!(*CANCELLED_NONCE.lock().unwrap(), Some(GATE_NONCE));
    usage.stop().await;
}

/// A polkit answer carries no frame, and the engine takes it without one.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_polkit_answer_sends_no_frame() {
    let usage = super::super::usage_tests::Usage::start().await;
    let pass = super::OwnerGate::fake(any_peer, fixed_challenge, no_cancel, right_verifier);
    let nonce = "22".repeat(kernel_security::owner_proof::NONCE_BYTES);
    let (action, frame) = super::answer_request(nonce.clone(), super::OwnerAnswer::Polkit);
    assert!(frame.is_none());
    assert_eq!(
        action,
        Action::SetAdvanced {
            on: true,
            nonce: Some(nonce),
            answer: Some(AdvancedAnswer::Polkit {}),
        }
    );
    assert!(page_of(served(&usage, &pass, action, frame).await).advanced);
    usage.stop().await;
}

/// Turning Advanced on with no answer is refused before any check.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn advanced_on_with_no_answer_is_refused() {
    let usage = super::super::usage_tests::Usage::start().await;
    let on = Action::SetAdvanced {
        on: true,
        nonce: None,
        answer: None,
    };
    assert_eq!(
        code(served(&usage, &super::OwnerGate::system(), on, None).await),
        "app_plugin_request_invalid"
    );
    usage.stop().await;
}

/// Outside tests the owner gate is built only by its system constructor, the fake one is
/// test code alone, and the transport passes the system gate to App plugins requests.
#[test]
fn outside_tests_only_the_system_gate_is_built_and_the_transport_passes_it() {
    let sources = crate::security_caps::tests::crate_sources();
    let outside = |pattern: &str| -> Vec<&std::path::PathBuf> {
        sources
            .iter()
            .filter(|(_, test, text)| !*test && text.contains(pattern))
            .map(|(path, _, _)| path)
            .collect()
    };
    assert!(outside("OwnerGate::fake(").is_empty());
    let system = outside("OwnerGate::system()");
    assert_eq!(system.len(), 1, "{system:?}");
    assert!(
        system[0].ends_with(
            std::path::Path::new("engine")
                .join("owner")
                .join("transport.rs")
        ),
        "{system:?}"
    );
    let (_, _, transport) = sources
        .iter()
        .find(|(path, test, _)| {
            !*test
                && path.ends_with(
                    std::path::Path::new("engine")
                        .join("owner")
                        .join("transport.rs"),
                )
        })
        .unwrap();
    assert_eq!(transport.matches("OwnerGate::system()").count(), 1);
    assert_eq!(transport.matches("app_plugins::serve(").count(), 1);
    let (_, _, gate) = sources
        .iter()
        .find(|(path, test, _)| {
            !*test
                && path.ends_with(
                    std::path::Path::new("engine")
                        .join("owner")
                        .join("transport")
                        .join("app_plugins.rs"),
                )
        })
        .unwrap();
    assert_eq!(gate.matches("fn fake(").count(), 1);
    assert!(gate.contains("#[cfg(test)]\n    pub(super) const fn fake("));
    assert_eq!(gate.matches("OwnerGate {").count(), 2);
    assert!(gate.contains("pub(super) struct OwnerGate {"));
    let start = gate.find("impl OwnerGate {").unwrap();
    let block = &gate[start..start + gate[start..].find("\n}\n").unwrap()];
    let literals = |text: &str| text.lines().filter(|line| line.trim() == "Self {").count();
    assert_eq!(literals(block), 2);
    let (system, fake) = block.split_once("#[cfg(test)]").unwrap();
    assert!(system.contains("pub(super) const fn system() -> Self {"));
    assert_eq!(literals(system), 1);
    assert_eq!(literals(fake), 1);
    let elsewhere: Vec<_> = sources
        .iter()
        .filter(|(path, test, text)| {
            !*test
                && text.contains("OwnerGate {")
                && !path.ends_with(
                    std::path::Path::new("engine")
                        .join("owner")
                        .join("transport")
                        .join("app_plugins.rs"),
                )
        })
        .map(|(path, _, _)| path)
        .collect();
    assert!(elsewhere.is_empty(), "{elsewhere:?}");
    assert!(
        sources
            .iter()
            .any(|(_, test, text)| *test && text.contains("OwnerGate::fake("))
    );
}

/// What one answer of the Advanced flow carried, copied out for a row to compare: the
/// nonce, the answer's kind and its credentials bytes, if any.
type Sent = std::sync::Arc<std::sync::Mutex<Option<(String, &'static str, Option<Vec<u8>>)>>>;

/// Runs the Advanced flow with a challenge that answers the given result, a prompt that
/// gives the given entry and counts its calls, and an answer step that records what it was
/// sent and refuses with `answered`. Inputs: the challenge result and the prompt's entry.
/// Output: the flow's result, the prompt count and what was sent.
async fn advanced_flow(
    challenge: Result<super::AdvancedChallenge, crate::engine::EngineError>,
    entry: super::Prompted,
) -> (
    Result<super::AppPluginsPage, crate::engine::EngineError>,
    usize,
    Option<(String, &'static str, Option<Vec<u8>>)>,
) {
    let prompts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let sent: Sent = std::sync::Arc::default();
    let counted = prompts.clone();
    let record = sent.clone();
    let result = super::advanced_on(
        || async move { challenge },
        move |asked: &super::AdvancedChallenge| {
            assert_eq!(
                asked.nonce,
                "22".repeat(kernel_security::owner_proof::NONCE_BYTES)
            );
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move { entry }
        },
        move |nonce: String, answer: super::OwnerAnswer| {
            let copied = match &answer {
                super::OwnerAnswer::Credentials(bytes) => ("credentials", Some(bytes.to_vec())),
                super::OwnerAnswer::Polkit => ("polkit", None),
                super::OwnerAnswer::Cancelled => ("cancelled", None),
            };
            *record.lock().unwrap() = Some((nonce, copied.0, copied.1));
            async { Err(crate::engine::EngineError("answered".into())) }
        },
    )
    .await;
    let count = prompts.load(std::sync::atomic::Ordering::SeqCst);
    let sent = sent.lock().unwrap().take();
    (result, count, sent)
}

fn flow_challenge() -> Result<super::AdvancedChallenge, crate::engine::EngineError> {
    Ok(super::AdvancedChallenge {
        nonce: "22".repeat(kernel_security::owner_proof::NONCE_BYTES),
        expires_in_ms: 60_000,
    })
}

/// A refused challenge (a dev build, a busy slot, a backoff) comes back as its code, and
/// the owner is never asked for a password.
#[tokio::test]
async fn a_refused_challenge_returns_its_code_and_never_prompts() {
    for refused in [
        "plugin_owner_proof_unsigned_client",
        "plugin_owner_proof_busy",
        "plugin_owner_proof_backoff",
    ] {
        let (result, prompts, sent) = advanced_flow(
            Err(crate::engine::EngineError(refused.into())),
            super::Prompted::Cancelled,
        )
        .await;
        assert_eq!(code(result), refused);
        assert_eq!(prompts, 0, "{refused}: no prompt");
        assert!(sent.is_none(), "{refused}: no answer");
    }
}

/// What the owner typed reaches the credentials answer byte for byte, NUL bytes included,
/// with the challenge's own nonce.
#[tokio::test]
async fn typed_bytes_reach_the_credentials_answer_byte_for_byte() {
    let typed = b"pa\0ss\xff word".to_vec();
    let (result, prompts, sent) = advanced_flow(
        flow_challenge(),
        super::Prompted::Typed(zeroize::Zeroizing::new(typed.clone())),
    )
    .await;
    assert_eq!(code(result), "answered");
    assert_eq!(prompts, 1);
    assert_eq!(
        sent,
        Some((
            "22".repeat(kernel_security::owner_proof::NONCE_BYTES),
            "credentials",
            Some(typed)
        ))
    );
}

/// A cancelled prompt and an empty entry each answer Cancelled with the challenge's nonce,
/// so the engine frees its one proof slot, and no frame is sent.
#[tokio::test]
async fn a_cancel_or_an_empty_entry_answers_cancelled_and_frees_the_slot() {
    for entry in [
        super::Prompted::Cancelled,
        super::Prompted::Typed(zeroize::Zeroizing::new(Vec::new())),
    ] {
        let (result, prompts, sent) = advanced_flow(flow_challenge(), entry).await;
        assert_eq!(code(result), "answered");
        assert_eq!(prompts, 1);
        assert_eq!(
            sent,
            Some((
                "22".repeat(kernel_security::owner_proof::NONCE_BYTES),
                "cancelled",
                None
            ))
        );
    }
}

/// Polkit asks the owner itself, so its answer carries no frame.
#[tokio::test]
async fn a_polkit_entry_answers_polkit_with_no_frame() {
    let (result, prompts, sent) = advanced_flow(flow_challenge(), super::Prompted::Polkit).await;
    assert_eq!(code(result), "answered");
    assert_eq!(prompts, 1);
    assert_eq!(
        sent,
        Some((
            "22".repeat(kernel_security::owner_proof::NONCE_BYTES),
            "polkit",
            None
        ))
    );
}
