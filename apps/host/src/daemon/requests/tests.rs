use super::{HELLO_REFUSED, HostOwner, PICK_REFUSED, Requests, STOP_WAIT, WIRE_REFUSED, bundled};
use crate::daemon::dispatch::Dispatch;
use crate::gateway::bundled_grants;
use crate::owner_auth::{Created, KEYS, KeyRoot, OwnerKeys};
use crate::sdk_storage::HostLog;
use crate::serving::Serving;
use crate::session::{self, SessionStore, system_fill};
use crate::store;
use crate::switches::HostSwitches;
use crazyagent_plugin_workflow::{Delta, encode_delta, serve};
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use kernel_storage::StorageError;
use kernel_storage::namespace::PLUGINS;
use kernel_storage::state_log::Draft;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

const PLUGIN: &str = "workflow";
const ENDED: &str = "WorkflowRunEnded";

/// The `events` body of a revision. Input: the revision. Output: the text.
fn body(revision: u64) -> Result<String, StorageError> {
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"r","client_id":"c"}}"#
    ))
}

/// Every bundled plugin of an id, the test grant a row opens a session under. Input: the id.
/// Output: the plugin, or none.
fn any_bundled(id: &str) -> Option<&'static str> {
    BUNDLED_GRANTS
        .iter()
        .map(|grant| grant.plugin)
        .find(|plugin| *plugin == id)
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
        any_bundled,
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
        Dispatch::new(
            state.path().to_path_buf(),
            bundled_grants(),
            HostSwitches::load(&writer),
            store::open(state.path()).unwrap(),
            Arc::new(Serving::new()),
        ),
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

/// As [`Rig::ask`], for a thread that holds the answerer alone.
fn ask_of(requests: &Requests, request: &Value) -> Value {
    let text = serde_json::to_vec(request).unwrap();
    let mut frame = u32::try_from(text.len()).unwrap().to_be_bytes().to_vec();
    frame.extend_from_slice(&text);
    let reply = requests.answer(frame);
    if reply.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&reply).unwrap()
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

    /// The same rig whose host `stop` can end. Input: what ending it does. Output: the rig.
    fn ending(self, end: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            requests: self.requests.stopping_with(Box::new(end)),
            ..self
        }
    }

    /// Sends one JSON request and parses the reply. Input: the request. Output: the reply
    /// JSON, or null for a reply with no bytes.
    fn ask(&self, request: &Value) -> Value {
        ask_of(&self.requests, request)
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
        self.session_of(PLUGIN)
    }

    /// Runs hello and open with the real capability for one plugin. Input: the plugin.
    /// Output: the session id's hex.
    fn session_of(&self, plugin: &str) -> String {
        let hello =
            self.ask(&json!({"op":"hello","wire":1,"packet":self.capability(),"plugin":plugin}));
        let token = hello["token"].as_str().expect("a token").to_owned();
        let opened = self.ask(&json!({"op":"open","token":token}));
        opened["session"].as_str().expect("a session").to_owned()
    }
}

/// A page keeps a copy of a picked folder under its own permission for what the copy is for,
/// and under nothing else.
#[test]
fn a_page_keeps_a_picked_folder_only_for_what_it_may_change() {
    let rig = rig();
    let picked = tempfile::tempdir().unwrap();
    fs::write(picked.path().join("SKILL.md"), "body\n").unwrap();
    let path = fs::canonicalize(picked.path()).unwrap();
    let keep = |plugin: &str, value: Value| {
        let session = rig.session_of(plugin);
        rig.ask(&json!({
            "op":"pick","session":session,"picking":"keep_folder","value":value.to_string()
        }))
    };
    for purpose in ["skill", "hooks"] {
        let kept = keep("packs-ui", json!([purpose, path]));
        assert_eq!(kept["done"], true, "{purpose}: {kept}");
        let other = keep("projects-ui", json!([purpose, path]));
        assert_eq!(other, json!({"refused": PICK_REFUSED}), "{purpose}");
    }
    assert_eq!(keep("memory-ui", json!(["notes", path]))["done"], true);
    for (page, purpose) in [
        ("memory-ui", "skill"),
        ("memory-ui", "hooks"),
        ("packs-ui", "notes"),
    ] {
        let other = keep(page, json!([purpose, path]));
        assert_eq!(other, json!({"refused": PICK_REFUSED}), "{page} {purpose}");
    }
    for value in [json!(["other", path]), json!([path]), json!(path)] {
        let kept = keep("packs-ui", value.clone());
        assert_eq!(kept, json!({"refused": PICK_REFUSED}), "{value}");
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
        br#"{"op":"version","newer":true}"#,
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
    let hello = rig.ask(&json!({"op":"hello","wire":1,"packet":rig.capability(),"plugin":PLUGIN}));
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
        let reply = rig.ask(&json!({"op":"hello","wire":1,"packet":packet,"plugin":PLUGIN}));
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
        "op":"hello","wire":1,"packet":Rig::packet(b"CAO1", 0, &tui),"plugin":PLUGIN
    }));
    assert!(ok["token"].is_string());
    let crossed = rig.ask(&json!({
        "op":"hello","wire":1,"packet":Rig::packet(b"CAO1", 1, &tui),"plugin":PLUGIN
    }));
    assert_eq!(crossed["refused"], HELLO_REFUSED);
}

/// A hello whose endpoint was replaced is refused even with the right capability.
#[test]
fn a_replaced_endpoint_refuses_the_hello() {
    let rig = rig();
    rig.unchanged.store(false, Ordering::SeqCst);
    let reply = rig.ask(&json!({"op":"hello","wire":1,"packet":rig.capability(),"plugin":PLUGIN}));
    assert_eq!(reply["refused"], HELLO_REFUSED);
}

/// A hello for a plugin the host does not bundle gets no token.
#[test]
fn a_hello_for_an_unknown_plugin_gets_no_token() {
    let rig = rig();
    let reply =
        rig.ask(&json!({"op":"hello","wire":1,"packet":rig.capability(),"plugin":"stranger"}));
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
        json!({"op":"hello","wire":1,"packet":wrong,"plugin":PLUGIN}),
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

/// The host store's revision, which only a committed write moves. Input: the rig. Output: it.
fn revision(rig: &Rig) -> i64 {
    rig.writer
        .query_row("SELECT revision FROM state WHERE id = 1", [], |row| {
            row.get(0)
        })
        .unwrap()
}

/// A hello whose wire is missing, another number or not a number is refused `wire_version`
/// before its packet is looked at, and one of a newer wire with more fields still is.
#[test]
fn a_hello_of_another_wire_version_is_refused_before_its_packet_is_checked() {
    let rig = rig();
    let wrong = Rig::packet(b"CAO1", 1, &[9; 32]);
    for request in [
        json!({"op":"hello","packet":wrong,"plugin":PLUGIN}),
        json!({"op":"hello","wire":2,"packet":wrong,"plugin":PLUGIN}),
        json!({"op":"hello","wire":"1","packet":wrong,"plugin":PLUGIN}),
        json!({"op":"hello","wire":2,"packet":rig.capability(),"plugin":PLUGIN,"newer":true}),
    ] {
        assert_eq!(rig.ask(&request)["refused"], WIRE_REFUSED, "{request}");
    }
    let admitted =
        rig.ask(&json!({"op":"hello","wire":1,"packet":rig.capability(),"plugin":PLUGIN}));
    assert!(admitted["token"].is_string());
}

/// `version` answers the host's version with no session and takes no other field.
#[test]
fn version_answers_the_hosts_version_without_a_session() {
    let rig = rig();
    assert_eq!(
        rig.ask(&json!({"op":"version"})),
        json!({
            "version": kernel_processes::version::VERSION,
            "build": kernel_processes::version::commit(),
            "pid": std::process::id(),
            "agents": 0,
            "work": {},
            "uncounted": false,
        })
    );
}

/// `stop` ends the host only for the owner packet of this start, and only a host that can
/// be ended.
#[test]
fn stop_takes_the_owner_packet_before_it_ends_the_host() {
    let rig = rig();
    let wrong = Rig::packet(b"CAO1", 1, &[9; 32]);
    let ends = Arc::new(AtomicBool::new(false));
    let stop = |packet: &str| json!({"op":"stop","packet":packet,"agents":true});
    assert_eq!(
        rig.ask(&stop(&rig.capability()))["refused"],
        "host_stop_unserved"
    );
    let flag = Arc::clone(&ends);
    let rig = rig.ending(move || flag.store(true, Ordering::SeqCst));
    assert_eq!(rig.ask(&stop(&wrong))["refused"], HELLO_REFUSED);
    assert!(!ends.load(Ordering::SeqCst));
    assert_eq!(rig.ask(&stop(&rig.capability())), json!({"stopping":true}));
    assert!(ends.load(Ordering::SeqCst));
}

/// A stop held back for longer than its client waits ends nothing, and the next one does.
#[test]
fn a_stop_nobody_waits_for_any_more_does_not_end_the_host() {
    let ends = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&ends);
    let mut rig = rig().ending(move || {
        count.fetch_add(1, Ordering::SeqCst);
    });
    rig.requests.stop_wait = Duration::from_millis(50);
    let stop = json!({"op":"stop","packet":rig.capability(),"agents":true});
    let installs = rig.requests.dispatch.installs();
    let (held, holding) = mpsc::channel();
    let (free, freed) = mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            installs.close(|_| {
                held.send(()).unwrap();
                let _ = freed.recv();
                Err(sdk::Refusal::Failed {
                    code: "agents_running".into(),
                })
            })
        });
        holding.recv().unwrap();
        let (said, saying) = mpsc::channel();
        let (requests, asked) = (&rig.requests, &stop);
        scope.spawn(move || said.send(ask_of(requests, asked)).unwrap());
        let early = saying.recv_timeout(Duration::from_millis(200));
        assert!(early.is_err(), "it waits for its turn");
        drop(free);
        assert_eq!(saying.recv().unwrap()["refused"], "host_stop_lapsed");
    });
    assert_eq!(ends.load(Ordering::SeqCst), 0);
    let installs = rig.requests.dispatch.installs();
    assert!(!installs.closing(), "the host goes on taking work");
    rig.requests.stop_wait = STOP_WAIT;
    for _ in 0..2 {
        assert_eq!(rig.ask(&stop), json!({"stopping":true}));
    }
    assert_eq!(ends.load(Ordering::SeqCst), 1);
}

/// Only a tier-3 bundled plugin may open a client session.
#[test]
fn only_a_tier_three_bundled_plugin_opens_a_client_session() {
    assert_eq!(bundled("keys-help"), Some("keys-help"));
    for grant in &BUNDLED_GRANTS {
        let ui = grant.tier == kernel_plugin_host::permission::Tier::T3;
        assert_eq!(
            bundled(grant.plugin),
            ui.then_some(grant.plugin),
            "{}",
            grant.plugin
        );
    }
}

/// A read call as a plugin with the grant returns its output raw, and commits nothing.
#[test]
fn a_read_call_returns_its_output_and_commits_nothing() {
    let rig = rig();
    let id = rig.session();
    let before = revision(&rig);
    for phase in ["render", "act"] {
        let reply = rig.ask(&json!({
            "op":"call","session":id,"capability":"storage.keys","phase":phase,
            "input":r#"{"after":null}"#
        }));
        assert_eq!(reply, json!({"output":{"keys":[],"more":false}}), "{phase}");
    }
    assert_eq!(revision(&rig), before);
}

/// A call as a plugin without the grant is the gateway's refusal in the `refusal` shape.
#[test]
fn a_call_without_the_grant_is_the_gateways_refusal() {
    let rig = rig();
    let id = rig.session_of("keys-help");
    let reply = rig.ask(&json!({
        "op":"call","session":id,"capability":"workflow.runs","phase":"render",
        "input":r#"{"after":null,"limit":10}"#
    }));
    assert!(reply["refusal"].is_object(), "{reply}");
    assert!(reply["refused"].is_null());
}

/// A write capability is refused in the render phase before the gateway and runs through
/// the gateway in act.
#[test]
fn a_write_call_is_refused_in_render_and_written_in_act() {
    let rig = rig();
    let id = rig.session();
    let input = r#"{"project":"p","workflow":"w","input":""}"#;
    let render = rig.ask(&json!({
        "op":"call","session":id,"capability":"workflow.start","phase":"render","input":input
    }));
    assert_eq!(render["refused"], "plugin_call_in_render");
    let act = rig.ask(&json!({
        "op":"call","session":id,"capability":"workflow.start","phase":"act","input":input
    }));
    assert_eq!(act["refusal"]["kind"], "tier_too_high", "{act}");
    let put = rig.ask(&json!({
        "op":"call","session":id,"capability":"storage.put","phase":"act",
        "input":r#"{"key":"k","value":""}"#
    }));
    assert!(put["output"].is_null() && put["refused"].is_null(), "{put}");
    assert!(put.as_object().unwrap().contains_key("output"), "{put}");
}

/// A call names no plugin and trusts no id: an unknown, malformed or closed session is
/// refused `session_unknown`, and a phase or a field outside the request set gets no bytes.
#[test]
fn a_call_needs_an_open_session_and_a_known_shape() {
    let rig = rig();
    let id = rig.session();
    let call = |session: &str| {
        rig.ask(&json!({
            "op":"call","session":session,"capability":"storage.keys","phase":"render",
            "input":r#"{"after":null}"#
        }))
    };
    assert_eq!(call("nope")["refused"], session::SESSION_UNKNOWN);
    assert_eq!(call(&"ef".repeat(32))["refused"], session::SESSION_UNKNOWN);
    assert_eq!(call(&id)["output"]["more"], false);
    rig.ask(&json!({"op":"close","session":id}));
    assert_eq!(call(&id)["refused"], session::SESSION_UNKNOWN);
    for bad in [
        json!({"op":"call","session":id,"capability":"storage.keys","phase":"run","input":"{}"}),
        json!({"op":"call","session":id,"capability":"storage.keys","input":"{}"}),
        json!({"op":"call","session":id,"capability":"storage.keys","phase":"render","input":"{}","plugin":"workflow"}),
        json!({"op":"confirm","session":id,"capability":"workflow.cancel"}),
    ] {
        assert_eq!(rig.ask(&bad), Value::Null, "{bad}");
    }
}

/// An unknown capability or an input the capability does not take is the SDK's refusal.
#[test]
fn an_unknown_capability_or_bad_input_is_a_refusal() {
    let rig = rig();
    let id = rig.session();
    for (capability, input) in [("nothing.here", "{}"), ("storage.keys", "not json")] {
        let reply = rig.ask(&json!({
            "op":"call","session":id,"capability":capability,"phase":"render","input":input
        }));
        assert!(reply["refusal"].is_object(), "{reply}");
    }
}

/// A confirm token is minted for a guarded capability of an open session and spent once by
/// the call of the same capability and input; anything else is one refusal.
#[test]
fn a_confirm_token_is_spent_once_by_its_own_call() {
    let rig = rig();
    let id = rig.session();
    let input = r#"{"run":"1"}"#;
    let mint = |capability: &str| {
        rig.ask(&json!({"op":"confirm","session":id,"capability":capability,"input":input}))
    };
    let call = |token: &str, input: &str| {
        rig.ask(&json!({
            "op":"call","session":id,"capability":"workflow.cancel","phase":"act",
            "input":input,"confirm":token
        }))
    };
    assert_eq!(mint("storage.put")["refused"], "confirm_not_guarded");
    let token = mint("workflow.cancel")["confirm"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(call(&token, r#"{"run":"2"}"#)["refused"], "confirm_refused");
    assert_eq!(call(&token, input)["refused"], "confirm_refused");
    let token = mint("workflow.cancel")["confirm"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(call(&token, input)["refusal"]["kind"], "tier_too_high");
    assert_eq!(call(&token, input)["refused"], "confirm_refused");
    assert_eq!(call("zz", input)["refused"], "confirm_refused");
}

/// A guarded call that runs outside the store lock is refused without a token, passes the
/// gateway with one, and spends it.
#[test]
fn a_call_outside_the_store_lock_needs_its_token_and_spends_it() {
    let rig = rig();
    let id = rig.session_of("models-ui");
    let input = r#"{"harness":"claude-code","account":"1","device_code":false}"#;
    let request = json!({
        "op":"call","session":id,"capability":"harness.sign_in","phase":"act","input":input
    });
    let bare = rig.ask(&request);
    assert_eq!(bare["refusal"]["code"], "capability_needs_owner", "{bare}");
    let token = rig.ask(&json!({
        "op":"confirm","session":id,"capability":"harness.sign_in","input":input
    }))["confirm"]
        .clone();
    let mut confirmed = request.clone();
    confirmed["confirm"] = token;
    let passed = rig.ask(&confirmed);
    assert!(passed["refused"].is_null(), "{passed}");
    assert_ne!(
        passed["refusal"]["code"], "capability_needs_owner",
        "{passed}"
    );
    assert_eq!(rig.ask(&confirmed)["refused"], "confirm_refused");
}

/// A paste for a plugin that keeps no key, or with a key that is no hex, empty or too long, is
/// refused before any call runs, and no reply carries what was sent.
#[test]
fn a_paste_that_cannot_be_taken_is_refused_without_echoing_it() {
    let rig = rig();
    let id = rig.session();
    let long = "61".repeat(1025);
    let cases = [
        ("keys-help", "736b"),
        ("no-such-plugin", "736b"),
        ("model-access", ""),
        ("model-access", "73k"),
        ("model-access", "zz"),
        ("model-access", long.as_str()),
    ];
    for (plugin, secret) in cases {
        let reply = rig.ask(&json!({
            "op":"paste","session":id,"capability":"model.add","input":"{}",
            "plugin":plugin,"hosts":[],"secret":secret
        }));
        assert_eq!(
            reply,
            json!({"refused":"paste_refused"}),
            "{plugin} {secret}"
        );
    }
}

#[test]
fn a_terminal_request_needs_a_session_and_is_no_capability() {
    let rig = rig();
    let action = json!({"do": "read", "id": "x", "from": 0});
    let unknown = rig.ask(&json!({"op": "terminal", "session": "00", "action": action}));
    assert_eq!(unknown["refused"], session::SESSION_UNKNOWN);
    let session = rig.session();
    let reply = rig.ask(&json!({"op": "terminal", "session": session, "action": action}));
    assert_eq!(reply["refused"], "terminal_unserved");
    assert!(
        sdk::CAPABILITIES
            .iter()
            .all(|known| !known.name.starts_with("terminal."))
    );
}

#[test]
fn a_running_workflow_is_running_work_a_stop_needs_the_owners_word_for() {
    let mut rig = rig();
    assert_eq!(rig.ask(&json!({"op":"version"}))["agents"], 0);
    let switches = HostSwitches::load(&rig.writer);
    crate::workflow_host::write(
        &mut rig.writer,
        &switches,
        &Arc::new(Serving::new()),
        &sdk::generated::workflow::START,
        |host| {
            let input = encode_delta(&Delta { sets: Vec::new() });
            serve::start(host, "p".to_owned(), "planning".to_owned(), input)
        },
    )
    .expect("the run starts");
    assert_eq!(rig.ask(&json!({"op":"version"}))["agents"], 1);
    let rig = rig.ending(|| {});
    let stop = |agents: bool| json!({"op":"stop","packet":rig.capability(),"agents":agents});
    assert_eq!(rig.ask(&stop(false))["refused"], "agents_running");
    assert_eq!(rig.ask(&stop(true)), json!({"stopping":true}));
}

#[cfg(unix)]
#[test]
fn an_editor_request_needs_a_session_and_is_no_capability() {
    let rig = rig();
    let action = json!({"do": "open", "project": "p1"});
    let unknown = rig.ask(&json!({"op": "editor", "session": "00", "action": action}));
    assert_eq!(unknown["refused"], "session_unknown");
    let session = rig.session();
    let asked =
        |action: Value| rig.ask(&json!({"op": "editor", "session": session, "action": action}));
    let opening = if cfg!(target_os = "macos") {
        "project_unknown"
    } else {
        "editor_platform_unqualified"
    };
    assert_eq!(asked(action)["refused"], opening);
    assert_eq!(
        asked(json!({"do": "open", "project": "p1", "path": "/"}))["refused"],
        "editor_action_invalid"
    );
    let declared: Vec<&str> = sdk::CAPABILITIES
        .iter()
        .map(|known| known.name)
        .filter(|name| name.starts_with("editor."))
        .collect();
    assert_eq!(
        declared,
        [
            "editor.spawn",
            "editor.extensions",
            "editor.approve_extension",
        ]
    );
}

#[test]
fn the_memory_page_picks_a_folder_and_its_files_become_notes() {
    let rig = rig();
    let picked = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(picked.path()).unwrap();
    fs::write(folder.join("style.md"), "Keep it short.\n").unwrap();
    fs::write(folder.join(".hidden.md"), "Never this.\n").unwrap();
    let session = rig.session_of("memory-ui");
    let call = |capability: &str, phase: &str, input: Value| {
        let input = input.to_string();
        rig.ask(&json!({
            "op":"call","session":session,"capability":capability,"phase":phase,"input":input
        }))
    };

    let picked = rig.ask(&json!({
        "op":"pick","session":session,"picking":"keep_folder","value":json!(["notes", folder]).to_string()
    }));
    assert_eq!(picked["done"], true, "{picked}");
    let project = json!({"project": "p1", "folder": picked["folder"]});
    let seen = call("memory.preview_folder", "render", project.clone());
    let found = json!([{"name": "style.md", "words": "Keep it short."}]);
    assert_eq!(seen["output"]["notes"], found, "{seen}");
    let read = json!({"project": "p1", "search": null, "after": null});
    let before = call("memory.notes", "render", read.clone());
    assert_eq!(before["output"]["notes"], json!([]), "{before}");

    let done = call("memory.import_folder", "act", project);
    assert_eq!(done["output"]["notes"], found, "{done}");
    let after = call("memory.notes", "render", read);
    assert_eq!(
        after["output"]["notes"][0]["text"], "Keep it short.",
        "{after}"
    );
}

#[test]
fn a_folder_is_kept_only_for_a_page_that_may_write_what_it_is_for() {
    let rig = rig();
    let picked = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(picked.path()).unwrap();
    let session = rig.session_of("projects-ui");
    let refused = rig.ask(&json!({
        "op":"pick","session":session,"picking":"keep_folder","value":json!(["notes", folder]).to_string()
    }));
    assert_eq!(refused["refused"], super::PICK_REFUSED, "{refused}");
}

#[test]
fn a_folder_of_more_files_than_one_reply_lists_is_refused_by_name() {
    let rig = rig();
    let session = rig.session_of("memory-ui");
    let preview = |files: usize| {
        let picked = tempfile::tempdir().unwrap();
        let folder = fs::canonicalize(picked.path()).unwrap();
        for n in 0..files {
            let words = format!("{n:0>width$}", width = 2000);
            fs::write(folder.join(format!("n{n}.md")), words).unwrap();
        }
        let picked = rig.ask(&json!({
            "op":"pick","session":session,"picking":"keep_folder","value":json!(["notes", folder]).to_string()
        }));
        let input = json!({"project": "p1", "folder": picked["folder"]}).to_string();
        rig.ask(&json!({
            "op":"call","session":session,"capability":"memory.preview_folder",
            "phase":"render","input":input
        }))
    };
    let most = preview(sdk::LIST_ITEMS_MAX);
    let names = most["output"]["notes"].as_array().expect("names");
    assert_eq!(names.len(), sdk::LIST_ITEMS_MAX, "{most}");
    assert!(
        names
            .iter()
            .all(|note| note["words"].as_str().is_some_and(|w| w.len() == 2000))
    );
    let more = preview(sdk::LIST_ITEMS_MAX + 1);
    assert_eq!(more["refusal"]["code"], "memory_folder_files", "{more}");
}

/// Two sessions keep one folder for notes. Its copy goes with the last page that shows it, and
/// one kept for a skill stays.
#[test]
fn a_copy_picked_for_notes_goes_with_the_last_page_that_shows_it() {
    let rig = rig();
    let picked = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(picked.path()).unwrap();
    let keep = |session: &str, purpose: &str, words: &str| {
        for name in ["style.md", "SKILL.md"] {
            fs::write(folder.join(name), words).unwrap();
        }
        let reply = rig.ask(&json!({
            "op":"pick","session":session,"picking":"keep_folder",
            "value":json!([purpose, folder]).to_string()
        }));
        let id = reply["folder"].as_str().expect("a copy");
        rig._state.path().join(crate::sdk_folders::STORE).join(id)
    };
    let close = |session: &str| {
        let closed = rig.ask(&json!({"op":"close","session":session}));
        assert_eq!(closed["closed"], true);
    };
    let (one, other) = (rig.session_of("memory-ui"), rig.session_of("memory-ui"));
    let (first, second) = (keep(&one, "notes", "A."), keep(&one, "notes", "B."));
    assert_eq!(keep(&other, "notes", "B."), second);
    let packs = rig.session_of("packs-ui");
    let skill = keep(&packs, "skill", "C.");
    close(&packs);
    assert!(skill.exists(), "a skill's copy went");
    close(&one);
    assert!(!first.exists(), "the copy of a closed page stayed");
    assert!(second.exists(), "a copy another page shows went");
    close(&other);
    assert!(!second.exists(), "the copy of the last page stayed");
}

#[test]
fn a_picked_copy_goes_after_its_import_or_cancel_unless_a_pack_names_it() {
    let mut rig = rig();
    let session = rig.session_of("memory-ui");
    let picked = tempfile::tempdir().unwrap();
    let folder = fs::canonicalize(picked.path()).unwrap();
    let kept = |rig: &Rig, words: &str| {
        fs::write(folder.join("style.md"), words).unwrap();
        let reply = rig.ask(&json!({
            "op":"pick","session":session,"picking":"keep_folder","value":json!(["notes", folder]).to_string()
        }));
        reply["folder"].as_str().expect("a copy").to_owned()
    };
    let call = |rig: &Rig, capability: &str, input: Value| {
        let input = input.to_string();
        let reply = rig.ask(&json!({
            "op":"call","session":session,"capability":capability,"phase":"act","input":input
        }));
        assert!(reply.get("output").is_some(), "{capability}: {reply}");
    };
    let held = |rig: &Rig, id: &str| {
        rig._state
            .path()
            .join(crate::sdk_folders::STORE)
            .join(id)
            .exists()
    };

    let imported = kept(&rig, "Imported.");
    assert!(held(&rig, &imported));
    let done = json!({"project": "p1", "folder": imported});
    call(&rig, "memory.import_folder", done);
    assert!(!held(&rig, &imported), "the copy of an import stayed");

    let cancelled = kept(&rig, "Cancelled.");
    call(&rig, "memory.drop_folder", json!({"folder": cancelled}));
    assert!(!held(&rig, &cancelled), "the copy of a cancel stayed");

    for (key, words) in [("skill.a", "A skill's."), ("hooks.a", "A hook's.")] {
        let used = kept(&rig, words);
        let tx = rig.writer.transaction().unwrap();
        {
            let log = crate::serving::writing(&tx, &Arc::new(Serving::new()));
            let storage = crate::sdk_storage::StorageCaps::new(&log, 1);
            let record = format!(r#"{{"folder":"{used}"}}"#).into_bytes();
            sdk::generated::storage::Provide::put(&storage, "packs", key.into(), record).unwrap();
        }
        tx.commit().unwrap();
        call(&rig, "memory.drop_folder", json!({"folder": used}));
        assert!(held(&rig, &used), "a pack's copy was dropped: {key}");
    }
}
