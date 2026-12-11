use super::{KIND_CALL_REFUSED, Writer, call_refused_closed, drain_refusals};
use crate::gateway::HostRefusals;
use bus_gateway::Refusals;
use kernel_common::names::ENGINE_DATABASE;
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use kernel_storage::StorageError;
use kernel_storage::namespace;
use kernel_storage::state_log::FenceCheck;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::settings::SAVE_QUIT;

/// The one `CallRefused` body a refused agent-quit save logs: ids only, no settings value.
const BODY: &[u8] =
    br#"{"plugin":"agent-quit","capability":"settings.save_quit","needs":"settings.write"}"#;

/// The time the rows' writer stamps its events with.
const AT: u64 = 1_700_000_000_000;

/// The refusal a fence that never passes answers with.
const FENCE_REFUSED: &str = "row_fence_refused";

/// A host store at revision 0: `state` and `events` as the kernel's store fixture builds
/// them, with the namespace tables; the first append creates the log. Output: its folder
/// and connection.
fn store() -> (tempfile::TempDir, Connection) {
    let temp = tempfile::tempdir().unwrap();
    let db = Connection::open(temp.path().join(ENGINE_DATABASE)).unwrap();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
         INSERT INTO state VALUES (1, 0);
         CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);",
    )
    .unwrap();
    namespace::initialize(&db).unwrap();
    (temp, db)
}

/// The `events` body the rows' writes publish. Input: the revision. Output: the text.
fn body(revision: u64) -> Result<String, StorageError> {
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"row-{revision}","client_id":"row"}}"#
    ))
}

/// A fence that passes every check. Output: the hook.
fn passing() -> FenceCheck {
    Box::new(|_| Ok(()))
}

/// A fence that refuses every check. Output: the hook.
fn refusing() -> FenceCheck {
    Box::new(|_| Err(StorageError(FENCE_REFUSED.to_owned())))
}

/// The writer the rows drain behind: a fence, the rows' `events` body and time, and no
/// trusted id beyond the bundled grants. Input: the fence. Output: the writer.
fn writer(fence: FenceCheck) -> Writer<'static> {
    Writer {
        fence,
        body,
        at_ms: AT,
        trusted: &[],
    }
}

/// Queues one first refusal of the agent-quit save in a sink, as the gateway reports it.
/// Input: the sink. Output: none.
fn refuse(sink: &HostRefusals) {
    refuse_as(sink, BUNDLED_GRANTS[0].plugin);
}

/// Queues one first refusal of the agent-quit save by a plugin id, as the gateway reports
/// it. Inputs: the sink and the plugin id. Output: none.
fn refuse_as(sink: &HostRefusals, plugin: &'static str) {
    let refusal = Refusal::NotGranted {
        capability: SAVE_QUIT.name,
        needs: SAVE_QUIT.needs,
    };
    sink.refused(plugin, &SAVE_QUIT, &refusal);
}

/// Every `plugins` event's kind, schema, time and body, in seq order, none when the store
/// has no log yet. Input: the store. Output: the rows.
fn logged(db: &Connection) -> Vec<(String, i64, i64, Vec<u8>)> {
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='state_log')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    if !exists {
        return Vec::new();
    }
    db.prepare(
        "SELECT kind, schema, at_ms, body FROM state_log WHERE aggregate='plugins' ORDER BY seq",
    )
    .unwrap()
    .query_map([], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

/// The store's `state` revision. Input: the store. Output: the revision.
fn revision(db: &Connection) -> i64 {
    db.query_row("SELECT revision FROM state WHERE id=1", [], |row| {
        row.get(0)
    })
    .unwrap()
}

/// The `events` row bodies the store holds, in cursor order. Input: the store. Output: the
/// bodies.
fn published(db: &Connection) -> Vec<String> {
    db.prepare("SELECT body FROM events ORDER BY cursor")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// A `CallRefused` body as JSON text. Inputs: the plugin, the capability and the
/// permission. Output: the bytes.
fn refused_body(plugin: &str, capability: &str, needs: &str) -> Vec<u8> {
    format!(r#"{{"plugin":"{plugin}","capability":"{capability}","needs":"{needs}"}}"#).into_bytes()
}

#[test]
fn an_empty_queue_drains_nothing_and_writes_nothing() {
    let (_temp, mut db) = store();
    let sink = HostRefusals::new();
    assert_eq!(
        drain_refusals(&mut db, writer(passing()), &sink).unwrap(),
        None
    );
    assert_eq!(logged(&db), Vec::new());
    assert_eq!(revision(&db), 0);
    assert_eq!(published(&db), Vec::<String>::new());
}

#[test]
fn each_first_refusal_drains_as_one_call_refused_event_with_its_kind_schema_time_and_body() {
    let (_temp, mut db) = store();
    let sink = HostRefusals::new();
    refuse(&sink);
    let drained = drain_refusals(&mut db, writer(passing()), &sink)
        .unwrap()
        .unwrap();
    assert_eq!(drained.appended, 1);
    assert_eq!(
        logged(&db),
        vec![(
            KIND_CALL_REFUSED.to_owned(),
            1,
            i64::try_from(AT).unwrap(),
            BODY.to_vec()
        )]
    );
}

#[test]
fn a_drain_returns_the_revision_its_own_commit_moved_and_publishes_it() {
    let (_temp, mut db) = store();
    let sink = HostRefusals::new();
    refuse(&sink);
    let drained = drain_refusals(&mut db, writer(passing()), &sink)
        .unwrap()
        .unwrap();
    assert_eq!(drained.revision, 1);
    assert_eq!(revision(&db), 1);
    assert_eq!(published(&db), vec![body(1).unwrap()]);
}

#[test]
fn a_refused_fence_writes_nothing_and_keeps_the_queue_for_the_next_drain() {
    let (_temp, mut db) = store();
    let sink = HostRefusals::new();
    refuse(&sink);
    assert_eq!(
        drain_refusals(&mut db, writer(refusing()), &sink)
            .err()
            .map(|refused| refused.0)
            .as_deref(),
        Some(FENCE_REFUSED)
    );
    assert_eq!(logged(&db), Vec::new());
    assert_eq!(revision(&db), 0);
    let drained = drain_refusals(&mut db, writer(passing()), &sink)
        .unwrap()
        .unwrap();
    assert_eq!(drained.appended, 1);
    assert_eq!(
        logged(&db)
            .into_iter()
            .map(|(_, _, _, body)| body)
            .collect::<Vec<Vec<u8>>>(),
        vec![BODY.to_vec()]
    );
}

#[test]
#[should_panic(expected = "a drain names only the ids its writer trusts")]
fn a_queued_id_the_writer_does_not_trust_stops_the_drain() {
    let (_temp, mut db) = store();
    let sink = HostRefusals::new();
    refuse_as(&sink, "stranger");
    let _ = drain_refusals(&mut db, writer(passing()), &sink);
}

#[test]
fn a_queued_id_the_writer_trusts_drains_as_its_own_event() {
    let (_temp, mut db) = store();
    let sink = HostRefusals::new();
    refuse_as(&sink, "stranger");
    let drained = drain_refusals(
        &mut db,
        Writer {
            trusted: &["stranger"],
            ..writer(passing())
        },
        &sink,
    )
    .unwrap()
    .unwrap();
    assert_eq!(drained.appended, 1);
    assert_eq!(
        logged(&db)
            .into_iter()
            .map(|(_, _, _, body)| body)
            .collect::<Vec<Vec<u8>>>(),
        vec![refused_body("stranger", SAVE_QUIT.name, SAVE_QUIT.needs)]
    );
}

#[test]
fn a_body_naming_a_plugin_the_writer_does_not_trust_is_not_closed() {
    let stranger = refused_body("stranger", SAVE_QUIT.name, SAVE_QUIT.needs);
    assert!(!call_refused_closed(&stranger, &[]));
    assert!(call_refused_closed(&stranger, &["stranger"]));
    assert!(call_refused_closed(BODY, &[]));
}

#[test]
fn a_closed_body_holds_only_its_three_keys_and_a_generated_capability() {
    let plugin = BUNDLED_GRANTS[0].plugin;
    for capability in sdk::CAPABILITIES {
        let body = refused_body(plugin, capability.name, capability.needs);
        assert!(call_refused_closed(&body, &[]), "{}", capability.name);
    }
    assert!(!call_refused_closed(
        &refused_body(plugin, SAVE_QUIT.name, "settings.read"),
        &[]
    ));
    assert!(!call_refused_closed(
        &refused_body(plugin, "made.up", SAVE_QUIT.needs),
        &[]
    ));
    let extra = format!(
        r#"{{"plugin":"{plugin}","capability":"{}","needs":"{}","value":"secret"}}"#,
        SAVE_QUIT.name, SAVE_QUIT.needs
    );
    assert!(!call_refused_closed(extra.as_bytes(), &[]));
}
