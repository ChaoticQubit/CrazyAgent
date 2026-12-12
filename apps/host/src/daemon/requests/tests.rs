use super::{HELLO_REFUSED, HostOwner, Requests, bundled};
use crate::gateway::bundled_grants;
use crate::owner_auth::{Created, KEYS, KeyRoot, OwnerKeys};
use crate::sdk_storage::HostLog;
use crate::session::{self, SessionStore, system_fill};
use crate::store;
use kernel_storage::StorageError;
use kernel_storage::namespace::PLUGINS;
use kernel_storage::state_log::Draft;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const PLUGIN: &str = "workflow";
const ENDED: &str = "WorkflowRunEnded";

/// The `events` body of a revision. Input: the revision. Output: the text.
fn body(revision: u64) -> Result<String, StorageError> {
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"r","client_id":"c"}}"#
    ))
}

/// A host's answerer over real owner keys and a real store, with the endpoint check a row can
/// flip.
struct Rig {
    _state: tempfile::TempDir,
    _owners: tempfile::TempDir,
    _created: Vec<Created>,
    owners_path: std::path::PathBuf,
    writer: Connection,
    unchanged: Arc<AtomicBool>,
    requests: Requests,
}

/// Builds the rig. Output: it.
fn rig() -> Rig {
    let state = tempfile::tempdir().unwrap();
    let owners = tempfile::tempdir().unwrap();
    let owners_path = fs::canonicalize(owners.path()).unwrap();
    fs::set_permissions(&owners_path, fs::Permissions::from_mode(0o700)).unwrap();
    let writer = store::open(state.path()).unwrap();
    let sessions = SessionStore::new(
        store::reader(state.path()).unwrap(),
        bundled_grants(),
        bundled,
        system_fill,
    );
    let root = KeyRoot::open(&owners_path).unwrap();
    let mut created = Vec::new();
    let keys = OwnerKeys::create(
        &root,
        [(true, HostOwner::of(0)), (true, HostOwner::of(1))],
        &mut created,
    )
    .unwrap();
    let unchanged = Arc::new(AtomicBool::new(true));
    let flag = Arc::clone(&unchanged);
    let requests = Requests::new(
        sessions,
        keys,
        Box::new(move || Ok(flag.load(Ordering::SeqCst))),
    );
    Rig {
        _state: state,
        _owners: owners,
        _created: created,
        owners_path,
        writer,
        unchanged,
        requests,
    }
}

impl Rig {
    /// The hex text of a packet with the desktop kind and the given token bytes. Input: the
    /// token. Output: the text.
    fn packet(magic: &[u8], tag: u8, token: &[u8]) -> String {
        let mut bytes = magic.to_vec();
        bytes.push(tag);
        bytes.extend_from_slice(token);
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// The packet of the real desktop capability. Output: the hex text.
    fn capability(&self) -> String {
        let token = fs::read(self.owners_path.join(KEYS[1])).unwrap();
        Self::packet(b"CAO1", 1, &token)
    }

    /// Sends one JSON request and parses the reply. Input: the request. Output: the reply
    /// JSON, or null for a reply with no bytes.
    fn ask(&self, request: &Value) -> Value {
        let text = serde_json::to_vec(request).unwrap();
        let mut frame = u32::try_from(text.len()).unwrap().to_be_bytes().to_vec();
        frame.extend_from_slice(&text);
        let reply = self.requests.answer(frame);
        if reply.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&reply).unwrap()
    }

    /// Appends one workflow event in its own committed request. Inputs: the bare kind and the
    /// body. Output: the seq.
    fn emit(&mut self, kind: &'static str, event: &[u8]) -> u64 {
        let tx = self.writer.transaction().unwrap();
        let seq = {
            let log = HostLog::writing(&tx, Box::new(|_| Ok(())), body);
            log.with(|appender| {
                appender.append_plugin(
                    PLUGIN,
                    &Draft {
                        aggregate: PLUGINS,
                        kind,
                        schema: 1,
                        at_ms: 1_000,
                        body: event,
                    },
                )
            })
            .unwrap()
        };
        tx.commit().unwrap();
        seq
    }

    /// Runs hello and open with the real capability. Output: the session id's hex.
    fn session(&self) -> String {
        let hello = self.ask(&json!({"op":"hello","packet":self.capability(),"plugin":PLUGIN}));
        let token = hello["token"].as_str().expect("a token").to_owned();
        let opened = self.ask(&json!({"op":"open","token":token}));
        opened["session"].as_str().expect("a session").to_owned()
    }
}

/// A request that does not parse gets no bytes at all, so a peer learns no shape from it.
#[test]
fn a_request_that_does_not_parse_gets_no_bytes() {
    let rig = rig();
    for body in [
        &b"hello"[..],
        b"{}",
        br#"{"op":"nope"}"#,
        br#"{"op":"open","token":"x","extra":1}"#,
        br#"{"op":"after","session":"x","stem":"s","kinds":[],"after":-1}"#,
    ] {
        let mut frame = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
        frame.extend_from_slice(body);
        assert!(rig.requests.answer(frame).is_empty());
    }
}

/// A frame with a length and no body trips the guard the reader keeps.
#[test]
#[should_panic(expected = "a served frame carries a body after its length")]
fn a_frame_with_no_body_trips_the_assertion() {
    let rig = rig();
    let _ = rig.requests.answer(vec![0, 0, 0, 0]);
}

/// A request that panics while it is served leaves its frame wiped and empty, and the
/// answered frame is wiped too, so a packet or token in either never stays in freed memory.
#[test]
fn a_frame_is_wiped_when_the_request_panics_and_when_it_is_answered() {
    let rig = rig();
    let mut frame = vec![0, 0, 0, 6];
    frame.extend_from_slice(b"secret");
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rig.requests.answer_with(&mut frame, |_| panic!("served"))
    }));
    assert!(panicked.is_err());
    assert!(
        frame.is_empty(),
        "the frame of a panicked request was wiped"
    );
    let mut frame = vec![0, 0, 0, 6];
    frame.extend_from_slice(b"secret");
    assert!(
        rig.requests
            .answer_with(&mut frame, |_| Vec::new())
            .is_empty()
    );
    assert!(
        frame.is_empty(),
        "the frame of an answered request was wiped"
    );
}

/// The whole path over the wire shape: the owner's hello, the token's open, a poll for events
/// after a cursor, and a close.
#[test]
fn hello_open_after_and_close_serve_one_session() {
    let mut rig = rig();
    let first = rig.emit(ENDED, b"one");
    let second = rig.emit(ENDED, b"two");
    let id = rig.session();
    let later = rig.ask(&json!({
        "op":"after","session":id,"stem":"workflow","kinds":[ENDED],"after":first
    }));
    let events = later["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["seq"], second);
    assert_eq!(events[0]["kind"], "plugin.workflow.WorkflowRunEnded");
    assert_eq!(events[0]["body_hex"], "74776f");
    assert_eq!(later["next"], second);
    assert_eq!(later["more"], false);
    assert_eq!(rig.ask(&json!({"op":"close","session":id}))["closed"], true);
    let after_close = rig.ask(&json!({
        "op":"after","session":id,"stem":"workflow","kinds":[ENDED],"after":0
    }));
    assert_eq!(after_close["refused"], session::SESSION_UNKNOWN);
    assert_eq!(
        rig.ask(&json!({"op":"close","session":id}))["closed"],
        false
    );
}

/// A token opens one session over the wire, and a second open with it is refused.
#[test]
fn a_token_used_twice_over_the_wire_is_refused() {
    let rig = rig();
    let hello = rig.ask(&json!({"op":"hello","packet":rig.capability(),"plugin":PLUGIN}));
    let token = hello["token"].as_str().unwrap();
    let first = rig.ask(&json!({"op":"open","token":token}));
    assert!(first["session"].is_string());
    let second = rig.ask(&json!({"op":"open","token":token}));
    assert_eq!(second["refused"], session::TOKEN_REFUSED);
}

/// A peer of the same user without the capability is refused, whatever it gets wrong, and
/// with one code.
#[test]
fn a_hello_without_the_owner_capability_is_refused() {
    let rig = rig();
    let real = fs::read(rig.owners_path.join(KEYS[1])).unwrap();
    let mut flipped = real.clone();
    flipped[0] ^= 1;
    let packets = [
        Rig::packet(b"CAO1", 1, &[7; 32]),
        Rig::packet(b"CAO1", 1, &flipped),
        Rig::packet(b"CAO1", 0, &real),
        Rig::packet(b"CAO1", 2, &real),
        Rig::packet(b"XXXX", 1, &real),
        Rig::packet(b"CAO1", 1, &real[1..]),
        "zz".repeat(37),
        String::new(),
    ];
    for packet in packets {
        let reply = rig.ask(&json!({"op":"hello","packet":packet,"plugin":PLUGIN}));
        assert_eq!(reply["refused"], HELLO_REFUSED, "{packet}");
        assert!(reply.get("token").is_none());
    }
}

/// A capability for one kind does not admit the other kind's slot, and the terminal's own
/// capability admits the terminal.
#[test]
fn each_capability_admits_its_own_kind() {
    let rig = rig();
    let tui = fs::read(rig.owners_path.join(KEYS[0])).unwrap();
    let ok = rig.ask(&json!({
        "op":"hello","packet":Rig::packet(b"CAO1", 0, &tui),"plugin":PLUGIN
    }));
    assert!(ok["token"].is_string());
    let crossed = rig.ask(&json!({
        "op":"hello","packet":Rig::packet(b"CAO1", 1, &tui),"plugin":PLUGIN
    }));
    assert_eq!(crossed["refused"], HELLO_REFUSED);
}

/// A hello whose endpoint was replaced is refused even with the right capability.
#[test]
fn a_replaced_endpoint_refuses_the_hello() {
    let rig = rig();
    rig.unchanged.store(false, Ordering::SeqCst);
    let reply = rig.ask(&json!({"op":"hello","packet":rig.capability(),"plugin":PLUGIN}));
    assert_eq!(reply["refused"], HELLO_REFUSED);
}

/// A hello for a plugin the host does not bundle gets no token.
#[test]
fn a_hello_for_an_unknown_plugin_gets_no_token() {
    let rig = rig();
    let reply = rig.ask(&json!({"op":"hello","packet":rig.capability(),"plugin":"stranger"}));
    assert_eq!(reply["refused"], session::PLUGIN_UNKNOWN);
}

/// A refusal never echoes the secret it was shown, whether packet, token or session id.
#[test]
fn a_refusal_carries_none_of_what_it_was_shown() {
    let rig = rig();
    let wrong = Rig::packet(b"CAO1", 1, &[9; 32]);
    let token = "ab".repeat(32);
    let id = "cd".repeat(32);
    for request in [
        json!({"op":"hello","packet":wrong,"plugin":PLUGIN}),
        json!({"op":"open","token":token}),
        json!({"op":"after","session":id,"stem":"workflow","kinds":[ENDED],"after":0}),
        json!({"op":"close","session":id}),
    ] {
        let reply = rig.ask(&request).to_string();
        for shown in [&wrong, &token, &id] {
            assert!(!reply.contains(shown.as_str()), "{reply}");
        }
    }
}

/// A session id that is not a secret's hex, or is unknown, is refused with one code.
#[test]
fn a_session_id_that_is_not_known_is_refused() {
    let rig = rig();
    for id in ["nope".to_owned(), "ef".repeat(32)] {
        let reply = rig.ask(&json!({
            "op":"after","session":id,"stem":"workflow","kinds":[ENDED],"after":0
        }));
        assert_eq!(reply["refused"], session::SESSION_UNKNOWN);
    }
}

/// A poll for a stem the session's plugin may not read is refused with its code.
#[test]
fn a_poll_for_a_stem_the_plugin_may_not_read_is_refused() {
    let rig = rig();
    let id = rig.session();
    let reply = rig.ask(&json!({
        "op":"after","session":id,"stem":"nothing","kinds":[ENDED],"after":0
    }));
    assert_eq!(reply["refused"], session::KINDS_REFUSED);
}
