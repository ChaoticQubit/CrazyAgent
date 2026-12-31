use super::{CALL_IN_RENDER, Dispatch, Phase};
use crate::gateway::{bundled_grants, host_refusals};
use crate::projects_served_tests::owner_confirmed;
use crate::sdk_storage::{HostLog, StorageCaps};
use crate::serving::{self, Serving};
use crate::session::{SessionStore, system_fill};
use crate::store;
use crate::switches::HostSwitches;
use bus_gateway::{AllOn, Confirms, Gateway, Grants};
use crazyagent_plugin_workflow::{EndReason, Head, Pending, State, encode_head};
use kernel_plugin_host::generated::permissions::{CONFIRMED, PERMISSIONS};
use kernel_processes::update::{Channel, read_channel};
use kernel_security::error::StoreError;
use kernel_security::secret::SecretString;
use kernel_security::store::{SecretRef, Store, reference};
use kernel_storage::fs_home::home;
use sdk::generated::envelope::capability;
use sdk::generated::storage::Provide;
use sdk::{Refusal, Tier};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;

/// A dispatcher over the host store of a state root. Inputs: the root, the grants and the
/// flag its writes are fenced by. Output: the dispatcher.
pub(super) fn over(root: &Path, grants: &'static Grants, serving: &Arc<Serving>) -> Dispatch {
    let writer = store::open(root).unwrap();
    Dispatch::new(
        root.to_path_buf(),
        grants,
        HostSwitches::load(&writer),
        writer,
        Arc::clone(serving),
    )
}
use std::sync::OnceLock;

/// A dispatcher over a fresh host store, its switches loaded after the seed ran. Input: the
/// seed, run on the store's writer first. Output: the folder that holds the store, a writer
/// and the dispatcher.
fn seeded(
    seed: impl FnOnce(&rusqlite::Connection),
) -> (tempfile::TempDir, rusqlite::Connection, Dispatch) {
    let root = tempfile::tempdir().unwrap();
    let writer = store::open(root.path()).unwrap();
    seed(&writer);
    let dispatch = over(root.path(), bundled_grants(), &Arc::new(Serving::new()));
    (root, writer, dispatch)
}

/// A dispatcher over a fresh host store. Output: as [`seeded`].
fn rig() -> (tempfile::TempDir, rusqlite::Connection, Dispatch) {
    seeded(|_| {})
}

const WATCH: &str = r#"{"after":null,"limit":10}"#;

/// One call parsed. Inputs: the dispatcher, the plugin, the phase, the capability and the
/// input. Output: the reply JSON.
fn call(dispatch: &Dispatch, plugin: &'static str, phase: Phase, cap: &str, input: &str) -> Value {
    serde_json::from_slice(&dispatch.call(plugin, phase, cap, input.as_bytes(), None)).unwrap()
}

/// A phase reads from its snake word, and no other word.
#[test]
fn a_phase_is_render_or_act() {
    assert_eq!(
        serde_json::from_str::<Phase>(r#""render""#).unwrap(),
        Phase::Render
    );
    assert_eq!(
        serde_json::from_str::<Phase>(r#""act""#).unwrap(),
        Phase::Act
    );
    assert!(serde_json::from_str::<Phase>(r#""Render""#).is_err());
}

/// The render rule keys on a capability's access: every write capability the SDK names is
/// refused in render, none is refused before the gateway in act, and no read capability
/// is refused.
#[test]
fn the_render_rule_follows_each_capabilitys_access() {
    let (_root, _writer, dispatch) = rig();
    for known in sdk::CAPABILITIES.iter() {
        let render = call(&dispatch, "workflow", Phase::Render, known.name, "{}");
        let act = call(&dispatch, "workflow", Phase::Act, known.name, "{}");
        match known.access {
            sdk::Access::Write => {
                assert_eq!(render["refused"], CALL_IN_RENDER, "{}", known.name);
                let unserved = !cfg!(unix) && known.name == "mcp.check";
                let refused = unserved.then_some("mcp_check_unserved");
                assert_eq!(act["refused"].as_str(), refused, "{}", known.name);
            }
            sdk::Access::Read => {
                assert!(render["refused"].is_null(), "{}", known.name);
                assert!(act["refused"].is_null(), "{}", known.name);
            }
        }
    }
}

/// A plugin the owner switched off before the host started reads off through a call, with the
/// gateway's refusal, while a plugin beside it still answers.
#[test]
fn a_switched_off_plugin_is_refused_by_the_call() {
    let (_root, _writer, dispatch) = seeded(|db| {
        db.execute(
            "INSERT INTO app_plugin_state (name, enabled) VALUES ('code:workflow', 0)",
            [],
        )
        .unwrap();
    });
    let keys = |plugin: &'static str| {
        call(
            &dispatch,
            plugin,
            Phase::Render,
            "storage.keys",
            r#"{"after":null}"#,
        )
    };
    assert_eq!(keys("workflow")["refusal"]["kind"], "plugin_off");
    assert_eq!(keys("keys-help")["refusal"]["kind"], "not_granted");
}

/// A refused call counts in the host's refusal sink, which a later leaf drains.
#[test]
fn a_gateway_refusal_reaches_the_host_sink() {
    let (_root, _writer, dispatch) = rig();
    let before = host_refusals().count("keys-help");
    let reply = call(
        &dispatch,
        "keys-help",
        Phase::Render,
        "storage.keys",
        r#"{"after":null}"#,
    );
    assert_eq!(reply["refusal"]["kind"], "not_granted");
    assert!(host_refusals().count("keys-help") > before);
}

/// The fs provider is wired: on a fresh host store a plugin with `fs.watch` reaches the
/// provider, which answers `fs_home_unset` for a home never saved.
#[test]
fn the_fs_provider_answers_a_watch_on_a_fresh_store_with_no_home() {
    let (_root, _writer, dispatch) = rig();
    let reply = call(&dispatch, "projects", Phase::Render, "fs.watch_home", WATCH);
    assert_eq!(
        reply,
        json!({"refusal":{"kind":"failed","code":"fs_home_unset"}})
    );
}

/// A store that cannot be opened answers a fixed code, never a panic.
#[test]
fn a_missing_store_is_a_fixed_refusal() {
    let dispatch = Dispatch::new(
        "/nonexistent/host/state".into(),
        bundled_grants(),
        HostSwitches::load(&rusqlite::Connection::open_in_memory().unwrap()),
        rusqlite::Connection::open_in_memory().unwrap(),
        Arc::new(Serving::new()),
    );
    let reply = call(
        &dispatch,
        "workflow",
        Phase::Render,
        "storage.keys",
        r#"{"after":null}"#,
    );
    assert_eq!(reply, json!({"refused":"session_store_failed"}));
}

/// A test grant table: the workflow plugin serving its namespace, and a viewer that reads
/// and resumes runs. Output: the table.
fn viewer_grants() -> &'static Grants {
    Box::leak(Box::new(
        Grants::new_serving(
            &[
                ("workflow", Tier::T1, &["storage.read", "storage.write"]),
                (
                    "viewer",
                    Tier::T3,
                    &[
                        "workflow.read",
                        "workflow.resume",
                        "workflow.events",
                        "workflow.cancel",
                    ],
                ),
            ],
            &[("workflow", "workflow")],
            &PERMISSIONS,
        )
        .unwrap(),
    ))
}

/// A served capability runs its served code through the gateway for a caller with the
/// permission, under a test grant table, and answers its output.
#[test]
fn a_served_read_call_answers_its_output_under_a_test_grant() {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), viewer_grants(), &Arc::new(Serving::new()));
    let reply = call(
        &dispatch,
        "viewer",
        Phase::Render,
        "workflow.runs",
        r#"{"after":null,"limit":10}"#,
    );
    assert!(reply["output"].is_object(), "{reply}");
}

/// Stores records of the workflow plugin in one committed write. Inputs: the state root and
/// the records.
fn stored(root: &Path, records: &[(&str, Vec<u8>)]) {
    let mut db = store::open(root).unwrap();
    let tx = db.transaction().unwrap();
    {
        let log = serving::writing(&tx, &Arc::new(Serving::new()));
        let storage = StorageCaps::new(&log, 1);
        for (key, value) in records {
            storage
                .put("workflow", (*key).to_owned(), value.clone())
                .unwrap();
        }
    }
    tx.commit().unwrap();
}

/// The head of a run that owes its end and nothing else. Output: its encoding.
fn owing_end() -> Vec<u8> {
    encode_head(&Head {
        project: "p".into(),
        workflow: "w".into(),
        graph_hash: [1; 32],
        step: 1,
        live: None,
        join: None,
        parent: None,
        depth: 0,
        paused: None,
        gaps: 0,
        pending: Some(Pending::End(EndReason::End)),
        state: State { values: Vec::new() },
    })
    .unwrap()
}

/// How many log records of one kind the store holds. Inputs: a connection and the kind.
/// Output: the number.
pub(super) fn logged(db: &rusqlite::Connection, kind: &str) -> i64 {
    db.query_row(
        "SELECT COUNT(*) FROM state_log WHERE kind = ?1",
        [kind],
        |row| row.get(0),
    )
    .unwrap()
}

const RUN_ONE: &str = "run/00000000000000000001";
const RUN_TWO: &str = "run/00000000000000000002";
const RESUME: &str = "{}";
const ENDED: &str = "plugin.workflow.WorkflowRunEnded";

/// A served write in the act phase commits its records and its event, and the event is on
/// the next poll of a session that may read it.
#[test]
fn an_act_write_that_emits_is_seen_by_the_next_after() {
    let root = tempfile::tempdir().unwrap();
    let writer = store::open(root.path()).unwrap();
    stored(
        root.path(),
        &[
            ("runs/count", 1u64.to_le_bytes().to_vec()),
            (RUN_ONE, owing_end()),
        ],
    );
    let dispatch = over(root.path(), viewer_grants(), &Arc::new(Serving::new()));
    let sessions = SessionStore::new(
        store::reader(root.path()).unwrap(),
        viewer_grants(),
        |_| Some("viewer"),
        system_fill,
    );
    let token = sessions.mint("viewer", 0, 1).unwrap();
    let id = sessions.open(&token, 1).unwrap();

    let reply = call(&dispatch, "viewer", Phase::Act, "workflow.resume", RESUME);

    assert_eq!(reply, json!({"output":0}));
    assert_eq!(logged(&writer, ENDED), 1);
    let page = sessions
        .after(&id, "workflow", &["WorkflowRunEnded"], 0, 2)
        .unwrap();
    assert_eq!(page.events.len(), 1);
}

/// A write that fails after it wrote and emitted leaves neither a record nor an event.
#[test]
fn a_failed_act_leaves_no_row() {
    let root = tempfile::tempdir().unwrap();
    let writer = store::open(root.path()).unwrap();
    stored(
        root.path(),
        &[
            ("runs/count", 2u64.to_le_bytes().to_vec()),
            (RUN_ONE, owing_end()),
            (RUN_TWO, vec![0xff]),
        ],
    );
    let dispatch = over(root.path(), viewer_grants(), &Arc::new(Serving::new()));

    let reply = call(&dispatch, "viewer", Phase::Act, "workflow.resume", RESUME);

    assert!(reply["refusal"].is_object(), "{reply}");
    assert_eq!(logged(&writer, ENDED), 0);
    let kept = call(
        &dispatch,
        "workflow",
        Phase::Render,
        "storage.get",
        &format!(r#"{{"key":"{RUN_ONE}"}}"#),
    );
    assert!(!kept["output"].is_null(), "{kept}");
}

/// A host that has stopped serving refuses a write at its fence and keeps nothing.
#[test]
fn a_stopped_host_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let stopped = Arc::new(Serving::new());
    let dispatch = over(root.path(), bundled_grants(), &stopped);
    stopped.stop();
    let put = call(
        &dispatch,
        "workflow",
        Phase::Act,
        "storage.put",
        r#"{"key":"k","value":""}"#,
    );
    assert!(put["refusal"].is_object(), "{put}");
    let get = call(
        &dispatch,
        "workflow",
        Phase::Render,
        "storage.get",
        r#"{"key":"k"}"#,
    );
    assert_eq!(get, json!({"output":null}));
}

/// A call the gateway refuses is logged as one `CallRefused` event, once for its pair.
#[test]
fn a_refused_call_appends_one_call_refused_event() {
    let (_root, writer, dispatch) = rig();
    for _ in 0..2 {
        let reply = call(
            &dispatch,
            "keys-help",
            Phase::Act,
            "storage.put",
            r#"{"key":"k","value":""}"#,
        );
        assert_eq!(reply["refusal"]["kind"], "not_granted");
    }
    assert_eq!(logged(&writer, "CallRefused"), 1);
}

/// A capability the owner confirms passes the gateway only with a spent token, and the
/// token lets through that one capability alone.
#[test]
fn a_guarded_call_needs_the_owners_token() {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), viewer_grants(), &Arc::new(Serving::new()));
    let input = r#"{"run":"1"}"#;
    let without = call(&dispatch, "viewer", Phase::Act, "workflow.cancel", input);
    assert_eq!(
        without,
        json!({"refusal":{"kind":"failed","code":"capability_needs_owner"}})
    );
    let mut table = Confirms::new();
    table
        .mint(b"t", b"s", "workflow.cancel", input.as_bytes(), 1)
        .unwrap();
    let confirmed = table
        .spend(b"t", b"s", "workflow.cancel", input.as_bytes(), 1)
        .unwrap();
    let reply: Value = serde_json::from_slice(&dispatch.call(
        "viewer",
        Phase::Act,
        "workflow.cancel",
        input.as_bytes(),
        Some(confirmed),
    ))
    .unwrap();
    assert_eq!(reply["refusal"]["code"], "workflow_run_unknown", "{reply}");
}

/// An editor extension is approved only with the owner's spent token, and the approval does
/// not wait for the store's write lock, since it downloads.
#[test]
fn approving_an_editor_extension_needs_the_owners_token() {
    const APPROVE: &str = "editor.approve_extension";
    let grants: &'static Grants = Box::leak(Box::new(
        Grants::new(&[("keys-help", Tier::T3, &["editor.approve"])]).unwrap(),
    ));
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), grants, &Arc::new(Serving::new()));
    let input = r#"{"project":"p","id":"acme.tool","version":"1.0.0"}"#;
    let without = call(&dispatch, "keys-help", Phase::Act, APPROVE, input);
    assert_eq!(
        without["refusal"]["code"], "capability_needs_owner",
        "{without}"
    );

    let mut table = Confirms::new();
    table
        .mint(b"t", b"s", APPROVE, input.as_bytes(), 1)
        .unwrap();
    let confirmed = table
        .spend(b"t", b"s", APPROVE, input.as_bytes(), 1)
        .unwrap();
    let held = dispatch.writer.lock().unwrap();
    let reply = std::thread::scope(|scope| {
        let (done, answered) = std::sync::mpsc::channel();
        let dispatch = &dispatch;
        scope.spawn(move || {
            let bytes = dispatch.call(
                "keys-help",
                Phase::Act,
                APPROVE,
                input.as_bytes(),
                Some(confirmed),
            );
            let _ = done.send(bytes);
        });
        let reply = answered.recv_timeout(std::time::Duration::from_secs(10));
        drop(held);
        reply
    });
    let reply: Value = serde_json::from_slice(&reply.expect("no store lock")).unwrap();
    assert_eq!(reply["refusal"]["code"], "cap_provider_absent", "{reply}");
}

/// A saved home is paged from the host's live watch, which follows the saved home when it
/// changes; a scan would answer generation 0.
#[test]
fn a_saved_home_is_served_from_the_live_watch() {
    let folder = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(folder.path()).unwrap();
    let (_root, mut writer, dispatch) = rig();
    let mut served = |home_name: &str, project: &str| {
        let saved = base.join(home_name);
        std::fs::create_dir_all(saved.join(project)).unwrap();
        let tx = writer.transaction().unwrap();
        home::set_home(&tx, &saved).unwrap();
        tx.commit().unwrap();
        let reply = call(&dispatch, "projects", Phase::Render, "fs.watch_home", WATCH);
        assert_eq!(reply["output"]["folders"], json!([project]), "{reply}");
        assert_ne!(reply["output"]["generation"], json!(0), "{reply}");
        assert_ne!(reply["output"]["generation"], json!("0"), "{reply}");
    };
    served("first", "alpha");
    served("second", "beta");
}

/// The bytes the seeded secret holds, which no reply may carry.
const VALUE: &str = "s3cr3t-value";

#[derive(Default)]
pub(crate) struct MemoryStore(pub(crate) Mutex<BTreeMap<SecretRef, Vec<u8>>>);

impl Store for MemoryStore {
    fn put(
        &self,
        service: &str,
        account: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        let found = reference(service, account)?;
        let value = secret.expose().as_bytes().to_vec();
        self.0.lock().unwrap().insert(found.clone(), value);
        Ok(found)
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        let value = self.0.lock().unwrap().get(found).cloned();
        value.map_or_else(
            || Err(StoreError::code("credential_missing")),
            SecretString::stored,
        )
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        self.0.lock().unwrap().remove(found);
        Ok(())
    }

    fn git_credential_helper(&self, _: &SecretRef, _: &str) -> Result<String, StoreError> {
        unreachable!("no call builds a git helper")
    }
}

/// A granted `secrets.find` answers a handle and a `net.request` to an unlisted host is
/// refused, neither carrying the value, and neither waits for the store's write lock.
#[test]
fn a_secret_is_found_by_handle_and_never_by_value_outside_the_write_lock() {
    let grants: &'static Grants = Box::leak(Box::new(
        Grants::new(&[("keys-help", Tier::T3, &["secrets.find", "net.request"])]).unwrap(),
    ));
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), grants, &Arc::new(Serving::new()));
    dispatch
        .security
        .use_store(Arc::new(MemoryStore::default()));
    dispatch
        .security
        .secrets(None)
        .keep(
            "keys-help",
            "token",
            &SecretString::new(VALUE.as_bytes().to_vec()).unwrap(),
            &["example.com".to_owned()],
        )
        .unwrap();
    let held = dispatch.writer.lock().unwrap();

    let found = call(
        &dispatch,
        "keys-help",
        Phase::Act,
        "secrets.find",
        r#"{"name":"token"}"#,
    );
    let sent = call(
        &dispatch,
        "keys-help",
        Phase::Act,
        "net.request",
        r#"{"request":{"method":"get","url":"https://example.com/","headers":[],"bearer":null,"form":[],"secret_form":[],"secret_headers":[],"json":null,"reply_headers":[],"capture":[]}}"#,
    );

    drop(held);
    assert!(!found["output"].is_null(), "{found}");
    assert_eq!(sent["refusal"]["code"], "net_host_refused", "{sent}");
    for reply in [found, sent] {
        assert!(!reply.to_string().contains(VALUE), "{reply}");
    }
}

/// A bundled plugin reaches the hosts its manifest lists, on their own port, and no
/// other host; a plugin with no manifest row reaches none.
#[test]
fn a_bundled_plugin_reaches_only_the_hosts_its_manifest_lists() {
    let root = tempfile::tempdir().unwrap();
    let security = super::security::Security::new(root.path());
    let egress = security.egress();
    let refused = Err(StoreError::code("net_host_refused"));
    assert_eq!(
        egress.allows("model-access", "https", "api.openai.com", 443),
        Ok(())
    );
    for (caller, host, port) in [
        ("model-access", "example.com", 443),
        ("model-access", "evil.api.openai.com", 443),
        ("model-access", "api.openai.com", 8443),
        ("keys-help", "api.openai.com", 443),
    ] {
        assert_eq!(
            egress.allows(caller, "https", host, port),
            refused,
            "{caller} {host}:{port}"
        );
    }
}

/// Every capability the generated list says the owner confirms is refused by the gateway
/// without a spent token, whatever the list holds.
#[test]
fn every_confirmed_capability_is_refused_without_the_owners_token() {
    assert!(!CONFIRMED.is_empty());
    let refusals = crate::gateway::HostRefusals::new();
    let mut needs: Vec<&'static str> = CONFIRMED
        .iter()
        .map(|name| {
            capability(name)
                .expect("a confirmed name is a capability")
                .needs
        })
        .collect();
    needs.sort_unstable();
    needs.dedup();
    let needs: &'static [&'static str] = needs.leak();
    let grants = Grants::new(&[("keys-help", Tier::T3, needs)]).unwrap();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    for name in CONFIRMED {
        let facts = capability(name).unwrap();
        let ran = std::cell::Cell::new(false);
        let result = gateway.bind("keys-help").call(
            facts,
            (),
            |()| Ok(()),
            |()| {
                ran.set(true);
                Ok(())
            },
            |()| Ok(()),
        );
        assert_eq!(
            result,
            Err(Refusal::Failed {
                code: "capability_needs_owner".to_owned()
            }),
            "{name}"
        );
        assert!(!ran.get(), "{name} reached its provider");
    }
}

/// A test grant table for the model provider: its rows' owner and a viewer of accounts.
/// Output: the table.
fn model_grants() -> &'static Grants {
    Box::leak(Box::new(
        Grants::new_serving(
            &[
                (
                    "model-access",
                    Tier::T1,
                    &["model_rows.probe", "model_rows.read", "model_rows.write"],
                ),
                ("viewer", Tier::T3, &["model.read", "model.write"]),
            ],
            &[("model", "model-access")],
            &PERMISSIONS,
        )
        .unwrap(),
    ))
}

/// A model server on this computer that answers one request with one model. Output: its
/// base address and the thread that served it.
fn model_server() -> (String, std::thread::JoinHandle<()>) {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!(
        "http://127.0.0.1:{}/v1",
        server.local_addr().unwrap().port()
    );
    let serving = std::thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut asked = [0u8; 512];
        assert!(stream.read(&mut asked).unwrap() > 0);
        stream
            .write_all(b"HTTP/1.0 200 OK\r\n\r\n{\"models\":[{\"name\":\"qwen:1b\"}]}")
            .unwrap();
    });
    (base, serving)
}

/// One act call made while another write holds the dispatcher's write lock and the store's
/// own. Inputs: the dispatcher, the capability and the input. Output: the reply, which must
/// arrive while both are held.
fn call_during_a_write(dispatch: &Dispatch, cap: &str, input: &str) -> Value {
    let held = dispatch.writer.lock().unwrap();
    held.execute_batch("BEGIN IMMEDIATE").unwrap();
    std::thread::scope(|scope| {
        let (answer, answered) = std::sync::mpsc::channel();
        scope.spawn(move || answer.send(call(dispatch, "viewer", Phase::Act, cap, input)));
        let reply = answered.recv_timeout(std::time::Duration::from_secs(10));
        held.execute_batch("ROLLBACK").unwrap();
        drop(held);
        reply.expect("the call waited for the write lock")
    })
}

#[test]
fn model_local_models_answers_while_another_write_holds_the_lock() {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), model_grants(), &Arc::new(Serving::new()));
    let (base, serving) = model_server();
    let input = json!({"url": base}).to_string();
    let reply = call_during_a_write(&dispatch, "model.local_models", &input);
    assert_eq!(reply["output"]["models"], json!(["qwen:1b"]), "{reply}");
    serving.join().unwrap();
}

#[test]
fn model_check_answers_while_another_write_holds_the_lock() {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), model_grants(), &Arc::new(Serving::new()));
    let (base, serving) = model_server();
    let draft = json!({"draft": {"provider": "local", "method": "url", "name": "here",
        "url": base, "model": "qwen:1b", "with_key": false}})
    .to_string();
    let added = call(&dispatch, "viewer", Phase::Act, "model.add", &draft);
    let writer = store::open(root.path()).unwrap();
    let told = "plugin.model-access.ModelChanged";
    assert_eq!(logged(&writer, told), 1);
    let unknown = r#"{"account":999,"name":"none"}"#;
    let refused = call(&dispatch, "viewer", Phase::Act, "model.rename", unknown);
    assert!(refused["output"].is_null(), "{refused}");
    assert_eq!(logged(&writer, told), 1);
    let input = json!({"account": added["output"]}).to_string();
    let reply = call_during_a_write(&dispatch, "model.check", &input);
    assert_eq!(reply["output"]["accepted"], true, "{reply}");
    serving.join().unwrap();
}

/// Starting an agent copies a project and launches a program, which reads the owner's
/// instructions over a store connection of its own, so no agent call holds the write lock.
#[test]
fn an_agent_call_answers_while_another_write_holds_the_lock() {
    static GRANTS: OnceLock<Grants> = OnceLock::new();
    let grants = GRANTS.get_or_init(|| {
        Grants::new_serving(
            &[
                ("agents", Tier::T2, &["agents.manage", "agents.read"]),
                ("viewer", Tier::T3, &["agent_desk.read", "agent_desk.write"]),
            ],
            &[("agent_desk", "agents")],
            &PERMISSIONS,
        )
        .unwrap()
    });
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), grants, &Arc::new(Serving::new()));
    let input = r#"{"project":"one","harness":"claude-code","task":"say hi"}"#;
    let reply = call_during_a_write(&dispatch, "agent_desk.start", input);
    assert_eq!(reply["refusal"]["code"], "cap_provider_absent", "{reply}");
}

/// An app for Windows starts no agent and opens no terminal of one, and is built without the
/// switch that lets the agents code be compiled there.
#[cfg(windows)]
#[test]
fn agents_and_their_terminals_are_refused_on_windows() {
    const { assert!(!cfg!(windows_agents), "no app and no row is built with it") };
    let (_root, _writer, dispatch) = rig();
    let start = r#"{"project":"one","harness":"claude-code","task":"say hi"}"#;
    for (phase, cap, input) in [
        (Phase::Act, "agents.start", start),
        (Phase::Render, "agents.counts", "{}"),
    ] {
        let reply = call(&dispatch, "agents", phase, cap, input);
        assert_eq!(reply["refusal"]["code"], "cap_provider_absent", "{reply}");
    }
    let opened = dispatch.terminal(json!({ "open": { "agent": "one" } }));
    let opened: Value = serde_json::from_slice(&opened).unwrap();
    assert_eq!(opened["refused"], "terminal_unserved", "{opened}");
}

/// The installer and setup reads are served to a plugin that holds them, and the program
/// search is absent while no host layout is recorded.
#[test]
fn a_client_reads_the_installer_queue_and_finds_no_programs_without_a_layout() {
    static GRANTS: OnceLock<Grants> = OnceLock::new();
    let grants = GRANTS.get_or_init(|| {
        Grants::new_serving(
            &[
                ("screen", Tier::T3, &["installer.read", "setup.read"]),
                (
                    "installers",
                    Tier::T2,
                    &["storage.read", "storage.write", "programs.find"],
                ),
            ],
            &[("installer", "installers"), ("setup", "installers")],
            &PERMISSIONS,
        )
        .unwrap()
    });
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), grants, &Arc::new(Serving::new()));
    let queued = call(&dispatch, "screen", Phase::Render, "installer.queued", "{}");
    assert_eq!(queued["output"], json!([]), "{queued}");
    let tools = call(&dispatch, "screen", Phase::Render, "setup.status", "{}");
    assert_eq!(tools["refusal"]["code"], "cap_provider_absent", "{tools}");
}

/// Removing a project takes its saved policy and folder lists with it and leaves the folder
/// on disk.
/// Stores one project and its host policy over a fresh store. Inputs: the state root and the
/// project id. Output: a connection to the store.
fn seeded_project(root: &Path, id: &str) -> rusqlite::Connection {
    let head = crazyagent_plugin_projects::head_key(id).expect("a project id");
    let mut record = vec![1, id.len() as u8];
    record.extend_from_slice(id.as_bytes());
    record.extend_from_slice(&11u16.to_le_bytes());
    record.extend_from_slice(b"kept-folder");
    record.extend_from_slice(&0u16.to_le_bytes());
    let mut db = store::open(root).unwrap();
    let tx = db.transaction().unwrap();
    {
        let log = serving::writing(&tx, &Arc::new(Serving::new()));
        let storage = StorageCaps::new(&log, 1);
        storage.put("projects", head.clone(), record).unwrap();
        storage
            .put("host_policy", id.to_owned(), b"{}".to_vec())
            .unwrap();
    }
    tx.commit().unwrap();
    db
}

#[test]
fn removing_a_project_forgets_its_policy_and_keeps_its_folder() {
    static GRANTS: OnceLock<Grants> = OnceLock::new();
    let grants = GRANTS.get_or_init(|| {
        Grants::new_serving(
            &[
                ("screen", Tier::T1, &["projects.remove"]),
                ("projects", Tier::T1, &["storage.read", "storage.write"]),
                ("workflow", Tier::T1, &["storage.read", "storage.write"]),
            ],
            &[("projects", "projects"), ("workflow", "workflow")],
            &PERMISSIONS,
        )
        .unwrap()
    });
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("kept-folder");
    std::fs::create_dir(&folder).unwrap();
    let id = "kept-folder-1";
    let head = crazyagent_plugin_projects::head_key(id).expect("a project id");
    let dispatch = over(root.path(), grants, &Arc::new(Serving::new()));
    let mut db = seeded_project(root.path(), id);
    let removed: Value = serde_json::from_slice(&dispatch.call(
        "screen",
        Phase::Act,
        "projects.remove",
        format!(r#"{{"project":"{id}"}}"#).as_bytes(),
        Some(owner_confirmed("projects.remove")),
    ))
    .unwrap();
    assert_eq!(removed["output"], json!(true), "{removed}");
    assert_eq!(logged(&db, "plugin.projects.ProjectsChanged"), 1);
    let tx = db.transaction().unwrap();
    let log = HostLog::reading(&tx);
    let storage = StorageCaps::new(&log, 1);
    assert_eq!(storage.get("host_policy", id.to_owned()).unwrap(), None);
    assert_eq!(storage.get("projects", head).unwrap(), None);
    assert!(folder.is_dir(), "the folder stays");
}

/// A test grant table: the app settings plugin serving its namespace and a screen holding
/// its permission. Output: the table.
fn settings_grants() -> &'static Grants {
    Box::leak(Box::new(
        Grants::new_serving(
            &[
                (
                    "app-settings",
                    Tier::T2,
                    &["settings.write", "update.write"],
                ),
                ("settings-ui", Tier::T3, &["app_settings.write"]),
            ],
            &[("app_settings", "app-settings")],
            &PERMISSIONS,
        )
        .unwrap(),
    ))
}

#[test]
fn a_served_quit_save_reaches_the_kernel_setting() {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), settings_grants(), &Arc::new(Serving::new()));
    let reply = call(
        &dispatch,
        "settings-ui",
        Phase::Act,
        "app_settings.save_quit",
        r#"{"settings":{"on_quit":"stop","left_running":"never","hours":8}}"#,
    );
    assert!(reply.get("output").is_some(), "{reply}");
    let mut db = store::open(root.path()).unwrap();
    let tx = db.transaction().unwrap();
    let saved = crate::sdk_settings::quit_settings(&tx).unwrap();
    assert_eq!(saved.hours, 8);
    assert_eq!(saved.on_quit, sdk::settings::OnQuit::Stop);
}

#[test]
fn a_channel_change_needs_the_owner_and_then_changes_the_channel() {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), settings_grants(), &Arc::new(Serving::new()));
    let input = r#"{"channel":"dev"}"#;
    let refused = call(
        &dispatch,
        "settings-ui",
        Phase::Act,
        "app_settings.set_channel",
        input,
    );
    assert!(
        refused.to_string().contains("capability_needs_owner"),
        "{refused}"
    );
    assert_eq!(read_channel(root.path()).unwrap(), Channel::Stable);
    let mut confirms = Confirms::default();
    confirms
        .mint(
            b"token",
            b"session",
            "app_settings.set_channel",
            input.as_bytes(),
            1,
        )
        .unwrap();
    let confirmed = confirms
        .spend(
            b"token",
            b"session",
            "app_settings.set_channel",
            input.as_bytes(),
            2,
        )
        .unwrap();
    let reply: Value = serde_json::from_slice(&dispatch.call(
        "settings-ui",
        Phase::Act,
        "app_settings.set_channel",
        input.as_bytes(),
        Some(confirmed),
    ))
    .unwrap();
    assert!(reply.get("output").is_some(), "{reply}");
    assert_eq!(read_channel(root.path()).unwrap(), Channel::Dev);
}

/// A write one bundled screen makes is on the next poll of another screen that shows the data.
#[test]
fn a_write_by_one_screen_is_polled_by_the_others_on_the_page() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("kept-folder")).unwrap();
    let id = "kept-folder-1";
    let _db = seeded_project(root.path(), id);
    let dispatch = over(root.path(), bundled_grants(), &Arc::new(Serving::new()));
    let sessions = SessionStore::new(
        store::reader(root.path()).unwrap(),
        bundled_grants(),
        |plugin| {
            ["projects-ui", "dashboard-ui"]
                .into_iter()
                .find(|known| *known == plugin)
        },
        system_fill,
    );
    let input = format!(r#"{{"project":"{id}"}}"#);
    let removed: Value = serde_json::from_slice(&dispatch.call(
        "project-ui",
        Phase::Act,
        "projects.remove",
        input.as_bytes(),
        Some(owner_confirmed("projects.remove")),
    ))
    .unwrap();
    assert_eq!(removed["output"], json!(true), "{removed}");

    for sibling in ["projects-ui", "dashboard-ui"] {
        let token = sessions.mint(sibling, 0, 1).unwrap();
        let session = sessions.open(&token, 1).unwrap();
        let page = sessions
            .after(&session, "projects", &["ProjectsChanged"], 0, 2)
            .unwrap();
        assert_eq!(page.events.len(), 1, "{sibling}");
    }
}

#[cfg(unix)]
#[test]
fn a_saved_account_key_is_read_only_for_the_host_the_owner_approved() {
    use crate::agents::Keys as _;
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let saver = super::security::Security::new(root.path());
    saver.use_store(Arc::clone(&store) as _);
    saver
        .secrets(None)
        .keep(
            "model-access",
            "account-3",
            &SecretString::new(VALUE.as_bytes().to_vec()).unwrap(),
            &["api.anthropic.com".to_owned()],
        )
        .unwrap();
    let keys = super::SavedKeys::holding(root.path(), store);
    let read = keys.key(3, "api.anthropic.com").expect("approved");
    assert_eq!(read.expose(), VALUE);
    assert_eq!(
        keys.key(3, "evil.example").err(),
        Some("agents_account_key_refused")
    );
    assert_eq!(
        keys.key(4, "api.anthropic.com").err(),
        Some("agents_account_key_missing")
    );
}

/// A test grant table: the GitHub plugin serving its namespace and a screen holding its
/// permissions. Output: the table.
fn github_grants() -> &'static Grants {
    Box::leak(Box::new(
        Grants::new_serving(
            &[
                (
                    "github",
                    Tier::T2,
                    &[
                        "net.request",
                        "secrets.find",
                        "secrets.forget",
                        "storage.read",
                        "storage.write",
                    ],
                ),
                (
                    "screen",
                    Tier::T3,
                    &[
                        "github.account",
                        "github.clone",
                        "github.publish",
                        "github.read",
                    ],
                ),
            ],
            &[("github", "github")],
            &PERMISSIONS,
        )
        .unwrap(),
    ))
}

#[test]
fn a_page_queues_a_github_sign_in_and_only_the_owner_clones_or_publishes() {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), github_grants(), &Arc::new(Serving::new()));
    dispatch
        .security
        .use_store(Arc::new(MemoryStore::default()));
    let queued = call(&dispatch, "screen", Phase::Act, "github.sign_in", "{}");
    let refused = cfg!(target_os = "linux").then_some("github_sign_in_unavailable");
    assert_eq!(queued["refusal"]["code"].as_str(), refused, "{queued}");
    let status = call(&dispatch, "screen", Phase::Render, "github.status", "{}");
    let state = match refused {
        None => "starting",
        Some(_) => "signed_out",
    };
    assert_eq!(status["output"]["state"], state, "{status}");
    let idle = call(
        &dispatch,
        "screen",
        Phase::Render,
        "github.clone_status",
        "{}",
    );
    assert_eq!(idle["output"]["state"], "idle", "{idle}");
    let idle = call(
        &dispatch,
        "screen",
        Phase::Render,
        "github.publish",
        r#"{"project":"p"}"#,
    );
    assert_eq!(idle["output"]["step"], "not_started", "{idle}");
    let clone = call(
        &dispatch,
        "screen",
        Phase::Act,
        "github.clone",
        r#"{"full_name":"o/n"}"#,
    );
    assert_eq!(
        clone["refusal"]["code"], "capability_needs_owner",
        "{clone}"
    );
    let approve = call(
        &dispatch,
        "screen",
        Phase::Act,
        "github.publish_approve",
        r#"{"project":"p","account":"o","full_name":"o/n","is_private":true,"description":"",
            "docs":false,"sends":"","older":[],"older_count":0,"lines":".env*\n*.pem"}"#,
    );
    assert_eq!(
        approve["refusal"]["code"], "capability_needs_owner",
        "{approve}"
    );
    let rule = r#"{"project":"p","rule":"wiki_off","on":false}"#;
    let rule = call(&dispatch, "screen", Phase::Act, "github.set_rule", rule);
    assert_eq!(rule["refusal"]["code"], "capability_needs_owner", "{rule}");
}
