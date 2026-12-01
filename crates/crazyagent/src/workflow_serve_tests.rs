use crate::sdk_emit::{Append, EngineEmits, TxLog};
use crate::sdk_storage::StorageProvider;
use crate::sdk_workflow::Graphs;
use bus_gateway::{AllOn, Gateway, Grants};
use crazyagent_plugin_workflow::{
    Caller, Delta, EndReason, Graph, Head, Pending, Value, decode_graph, decode_head, encode_delta,
    encode_head, serve,
};
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use kernel_storage::namespace::{self, Namespace};
use rusqlite::{Connection, OptionalExtension};
use sdk::generated::workflow::{self, BlockDone, Outcome, Serve};
use sdk::generated::workflow_graphs::{self, Provide};
use sdk::{Capability, Refusal};
use sdk_host::{Bound, Providers};
use sha2::Digest;

/// The plugin id the workflow runtime runs under.
const PLUGIN: &str = "workflow";

/// The time the rows run at: minute 1000.
const AT: u64 = 1_000 * 60_000;

/// The project every row's run belongs to.
const PROJECT: &str = "p1";

/// A hosted engine store with the log, namespace and budget tables, at revision 0.
/// Output: the connection.
fn store() -> Connection {
    let db = crate::settings_log::tests::store();
    crate::state_log::initialize(&db).unwrap();
    db
}

/// The store's `state` revision. Input: the connection. Output: it.
fn revision(db: &Connection) -> u64 {
    let revision: i64 = db
        .query_row("SELECT revision FROM state WHERE id=1", [], |row| {
            row.get(0)
        })
        .unwrap();
    u64::try_from(revision).unwrap()
}

/// Runs one call of the workflow plugin as one owner request on the real gateway: the
/// storage provider and the emit sink share the request's one log, a refused call rolls
/// the request back, a kept one commits it after the log's health check. Inputs: the
/// store, the capability the call acts for and the call. Output: the call's result.
fn request<T>(
    db: &mut Connection,
    capability: &'static Capability,
    act: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let next = revision(db) + 1;
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next });
    let grants = Grants::from_table(&BUNDLED_GRANTS, &PERMISSIONS).expect("the grants build");
    let refusals = crate::sdk_slice::EngineRefusals::new();
    let storage = StorageProvider::writing(&tx, &log, AT, &BUNDLED_GRANTS, &PERMISSIONS);
    let graphs = Graphs;
    let emits = EngineEmits::new(&log, AT);
    let gateway = Gateway::new(&grants, &refusals, &AllOn).with_emits(&emits);
    let providers = Providers {
        context_rows: &crate::security_caps::Absent,
        editor: &crate::security_caps::Absent,
        events: &storage,
        fs: &crate::security_caps::Absent,
        model_rows: &crate::security_caps::Absent,
        net: &crate::security_caps::Absent,
        process: &crate::sdk_install::InstallCaps::UNREGISTERED,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        storage: &storage,
        update: &crate::security_caps::Absent,
        workflow_graphs: &graphs,
    };
    let result = gateway.bind_for(PLUGIN, capability, |caller| {
        act(&Bound::new(caller, &providers))
    });
    log.healthy().unwrap();
    drop(log);
    match result.is_ok() {
        true => tx.commit().unwrap(),
        false => drop(tx),
    }
    result
}

/// Starts a run of a bundled workflow with an encoded input. Inputs: the store, the
/// workflow name and the input. Output: the run id, or the refusal.
fn start(db: &mut Connection, name: &str, input: &Delta) -> Result<u64, Refusal> {
    let input = encode_delta(input);
    request(db, &workflow::START, |host| {
        serve::start(host, PROJECT.to_owned(), name.to_owned(), input)
    })
}

/// Finishes a block of a run as a block plugin. Inputs: the store, the run, the block
/// name, the item index, the outcome and the encoded output. Output: the answer, or the
/// refusal.
fn done(
    db: &mut Connection,
    run: u64,
    block: &str,
    item: Option<u16>,
    outcome: Outcome,
    output: Vec<u8>,
) -> Result<BlockDone, Refusal> {
    request(db, &workflow::BLOCK_DONE, |host| {
        serve::block_done(
            host,
            run,
            block.to_owned(),
            item,
            outcome,
            output,
            Caller::Plugin,
        )
    })
}

/// The bundled graph of a name, decoded. Input: the name. Output: the graph.
fn graph(name: &str) -> Graph {
    decode_graph(crate::sdk_workflow::bundled(name).unwrap()).unwrap()
}

/// The index of a field of a graph. Inputs: the graph and the field name. Output: it.
fn field(graph: &Graph, name: &str) -> u8 {
    let at = graph.fields.iter().position(|field| field.name == name);
    u8::try_from(at.expect("the field is in the graph")).unwrap()
}

/// The index of a block of a graph. Inputs: the graph and the block name. Output: it.
fn block(graph: &Graph, name: &str) -> u8 {
    let at = graph.blocks.iter().position(|block| block.name == name);
    u8::try_from(at.expect("the block is in the graph")).unwrap()
}

/// A delta setting one field. Inputs: the field and the value. Output: the delta.
fn set(field: u8, value: Value) -> Delta {
    Delta {
        sets: vec![(field, value)],
    }
}

/// The encoded delta that sets nothing.
fn nothing() -> Vec<u8> {
    encode_delta(&Delta { sets: Vec::new() })
}

/// The workflow plugin's namespace. Output: it.
fn own() -> Namespace {
    Namespace::for_plugin(PLUGIN).unwrap()
}

/// The stored head of a run, decoded against a graph. Inputs: the store, the graph and
/// the run. Output: the head, none when the run has no head.
fn head(db: &Connection, graph: &Graph, run: u64) -> Option<Head> {
    let bytes = record(db, &format!("run/{run:020}"))?;
    Some(decode_head(graph, &bytes).unwrap())
}

/// One stored record of the workflow plugin. Inputs: the store and the key. Output: the
/// value, none when the key holds none.
fn record(db: &Connection, key: &str) -> Option<Vec<u8>> {
    db.query_row(
        "SELECT value FROM plugin_records WHERE plugin=?1 AND key=?2",
        rusqlite::params![PLUGIN, key],
        |row| row.get(0),
    )
    .optional()
    .unwrap()
}

/// Every stored record of the workflow plugin as key and value. Input: the store.
/// Output: them, in key order.
fn records(db: &Connection) -> Vec<(String, Vec<u8>)> {
    db.prepare("SELECT key, value FROM plugin_records WHERE plugin=?1 ORDER BY key")
        .unwrap()
        .query_map([PLUGIN], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Replaces the stored head of a run, as a changed graph or an old pause would leave it.
/// Inputs: the store, the run and the head. Output: none.
fn put_head(db: &mut Connection, run: u64, head: &Head) {
    let bytes = encode_head(head).unwrap();
    let next = revision(db) + 1;
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next });
    log.with(|appender| {
        namespace::put(appender, &own(), &format!("run/{run:020}"), &bytes, AT)
            .map_err(|error| crate::engine::EngineError(error.0))
    })
    .unwrap();
    drop(log);
    tx.commit().unwrap();
}

/// The workflow events logged so far, as kind and JSON body, in seq order; none before
/// the first append creates the log table. Input: the store. Output: them.
fn events(db: &Connection) -> Vec<(String, serde_json::Value)> {
    let tables: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='state_log'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    if tables == 0 {
        return Vec::new();
    }
    db.prepare("SELECT kind, body FROM state_log WHERE kind LIKE 'plugin.workflow.%' ORDER BY seq")
        .unwrap()
        .query_map([], |row| {
            let kind: String = row.get(0)?;
            let body: Vec<u8> = row.get(1)?;
            Ok((kind, body))
        })
        .unwrap()
        .map(Result::unwrap)
        .map(|(kind, body)| {
            let kind = kind.trim_start_matches("plugin.workflow.").to_owned();
            (kind, serde_json::from_slice(&body).unwrap())
        })
        .collect()
}

/// The kinds of the workflow events logged so far. Input: the store. Output: them.
fn kinds(db: &Connection) -> Vec<String> {
    events(db).into_iter().map(|(kind, _)| kind).collect()
}

/// Fills the workflow plugin's emit budget for the rows' minute, over any count its earlier
/// emits in that minute left. Input: the store. Output: none.
fn budget_spent(db: &Connection) {
    db.execute(
        "INSERT INTO plugin_emit_minutes VALUES (?1, ?2, 600) \
         ON CONFLICT(plugin, minute) DO UPDATE SET count = 600",
        rusqlite::params![PLUGIN, (AT / 60_000) as i64],
    )
    .unwrap();
}

/// The `Rejected` refusal of a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// A team run whose master asked for three leads, so its fan-out announced three items.
/// Input: the store. Output: the run.
fn fanned_out(db: &mut Connection) -> u64 {
    let team = graph("team");
    let run = start(db, "team", &Delta { sets: Vec::new() }).unwrap();
    let leads = Value::List(vec!["a".into(), "b".into(), "c".into()]);
    let output = encode_delta(&set(field(&team, "spawns"), leads));
    assert_eq!(
        done(db, run, "master", None, Outcome::Done, output),
        Ok(BlockDone::Accepted)
    );
    run
}

#[test]
fn start_puts_a_head_and_announces_the_first_block() {
    let mut db = store();
    let team = graph("team");
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let head = head(&db, &team, run).expect("the run has a head");
    assert_eq!(head.project, PROJECT);
    assert_eq!(head.workflow, "team");
    assert_eq!(head.live, Some(block(&team, "master")));
    assert_eq!(kinds(&db), ["WorkflowRunStarted", "WorkflowBlockStarted"]);
    let (_, announce) = &events(&db)[1];
    assert_eq!(announce["block"], "master");
    assert_eq!(announce["kind"], "agent");
    assert_eq!(announce["run"], run);
}

#[test]
fn start_of_an_unknown_workflow_is_refused() {
    let mut db = store();
    let started = start(&mut db, "nope", &Delta { sets: Vec::new() });
    assert_eq!(started, Err(rejected("workflow_unknown")));
    assert!(records(&db).is_empty());
    assert!(kinds(&db).is_empty());
}

#[test]
fn the_257th_live_run_is_refused() {
    let mut db = store();
    for _ in 0..256 {
        start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    }
    let before = records(&db);
    let started = start(&mut db, "team", &Delta { sets: Vec::new() });
    assert_eq!(started, Err(rejected("workflow_runs_full")));
    assert_eq!(records(&db), before);
}

#[test]
fn a_start_refused_by_the_emit_budget_leaves_no_run() {
    let mut db = store();
    budget_spent(&db);
    let started = start(&mut db, "team", &Delta { sets: Vec::new() });
    assert_eq!(
        started,
        Err(Refusal::Failed {
            code: "capability_emit_budget".to_owned()
        })
    );
    assert!(records(&db).is_empty());
    assert!(kinds(&db).is_empty());
}

#[test]
fn block_done_merges_steps_puts_the_head_and_emits_one_batch() {
    let mut db = store();
    let team = graph("team");
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let output = encode_delta(&Delta {
        sets: vec![
            (field(&team, "done"), Value::Bool(true)),
            (field(&team, "ask_before_merge"), Value::Bool(true)),
        ],
    });
    let answer = done(&mut db, run, "master", None, Outcome::Done, output);
    assert_eq!(answer, Ok(BlockDone::Accepted));
    let head = head(&db, &team, run).unwrap();
    assert_eq!(head.live, Some(block(&team, "approve")));
    assert_eq!(head.step, 1);
    let logged = events(&db);
    let kinds: Vec<&str> = logged.iter().map(|(kind, _)| kind.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "WorkflowRunStarted",
            "WorkflowBlockStarted",
            "WorkflowStepped",
            "WorkflowBlockStarted"
        ]
    );
    assert_eq!(logged[2].1["block"], "master");
    assert_eq!(logged[2].1["outcome"], "done");
    assert_eq!(logged[3].1["block"], "approve");
    assert_eq!(logged[3].1["kind"], "ask_owner");
}

#[test]
fn a_stale_block_done_returns_stale_and_changes_nothing() {
    let mut db = store();
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let records_before = records(&db);
    let kinds_before = kinds(&db);
    let revision_before = revision(&db);
    let answer = done(&mut db, run, "land", None, Outcome::Done, nothing());
    assert_eq!(answer, Ok(BlockDone::Stale));
    assert_eq!(records(&db), records_before);
    assert_eq!(kinds(&db), kinds_before);
    assert_eq!(revision(&db), revision_before);
}

#[test]
fn a_repeated_announce_finish_is_stale_not_an_error() {
    let mut db = store();
    let run = fanned_out(&mut db);
    assert_eq!(
        done(&mut db, run, "lead", Some(1), Outcome::Done, nothing()),
        Ok(BlockDone::Accepted)
    );
    let records_before = records(&db);
    let again = done(&mut db, run, "lead", Some(1), Outcome::Done, nothing());
    assert_eq!(again, Ok(BlockDone::Stale));
    assert_eq!(records(&db), records_before);
}

#[test]
fn block_done_on_an_unknown_run_is_stale() {
    let mut db = store();
    let answer = done(&mut db, 99, "master", None, Outcome::Done, nothing());
    assert_eq!(answer, Ok(BlockDone::Stale));
    assert!(records(&db).is_empty());
}

#[test]
fn a_block_done_naming_no_block_of_the_graph_is_refused_before_step() {
    let mut db = store();
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let records_before = records(&db);
    let answer = done(&mut db, run, "nowhere", None, Outcome::Done, nothing());
    assert_eq!(answer, Err(rejected("workflow_block_unknown")));
    assert_eq!(records(&db), records_before);
}

#[test]
fn a_block_done_naming_a_fan_out_child_as_the_stepped_block_is_refused_before_step() {
    let mut db = store();
    let run = fanned_out(&mut db);
    let records_before = records(&db);
    let answer = done(&mut db, run, "lead", None, Outcome::Done, nothing());
    assert_eq!(answer, Err(rejected("workflow_block_unknown")));
    assert_eq!(records(&db), records_before);
}

#[test]
fn a_block_done_naming_start_or_end_is_refused_before_step() {
    let mut db = store();
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let records_before = records(&db);
    for name in ["start", "end"] {
        let answer = done(&mut db, run, name, None, Outcome::Done, nothing());
        assert_eq!(answer, Err(rejected("workflow_block_unknown")), "{name}");
    }
    assert_eq!(records(&db), records_before);
}

#[test]
fn an_item_index_past_255_is_refused_before_step() {
    let mut db = store();
    let run = fanned_out(&mut db);
    let records_before = records(&db);
    let answer = done(
        &mut db,
        run,
        "lead",
        Some(256 + 1),
        Outcome::Done,
        nothing(),
    );
    assert_eq!(answer, Err(rejected("workflow_block_unknown")));
    assert_eq!(records(&db), records_before);
}

#[test]
fn an_item_index_past_the_join_is_stale() {
    let mut db = store();
    let run = fanned_out(&mut db);
    let records_before = records(&db);
    let answer = done(&mut db, run, "lead", Some(3), Outcome::Done, nothing());
    assert_eq!(answer, Ok(BlockDone::Stale));
    assert_eq!(records(&db), records_before);
}

#[test]
fn a_plugin_cannot_finish_an_ask_owner_block() {
    let mut db = store();
    let team = graph("team");
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let output = encode_delta(&Delta {
        sets: vec![
            (field(&team, "done"), Value::Bool(true)),
            (field(&team, "ask_before_merge"), Value::Bool(true)),
        ],
    });
    done(&mut db, run, "master", None, Outcome::Done, output).unwrap();
    let records_before = records(&db);
    let answer = done(&mut db, run, "approve", None, Outcome::Done, vec![0, 0, 0]);
    assert_eq!(answer, Err(rejected("workflow_ask_owner_caller")));
    assert_eq!(records(&db), records_before);
}

#[test]
fn a_fan_out_of_3_announces_3_and_steps_once_after_the_third() {
    let mut db = store();
    let team = graph("team");
    let run = fanned_out(&mut db);
    let announces: Vec<serde_json::Value> = events(&db)
        .into_iter()
        .filter(|(kind, body)| kind == "WorkflowBlockStarted" && body["block"] == "lead")
        .map(|(_, body)| body)
        .collect();
    assert_eq!(announces.len(), 3);
    for (at, (announce, text)) in announces.iter().zip(["a", "b", "c"]).enumerate() {
        assert_eq!(announce["index"], at);
        assert_eq!(announce["item"], text);
    }
    for item in [0, 2] {
        let answer = done(&mut db, run, "lead", Some(item), Outcome::Done, nothing());
        assert_eq!(answer, Ok(BlockDone::Accepted));
        assert_eq!(
            head(&db, &team, run).unwrap().live,
            Some(block(&team, "leads"))
        );
    }
    let answer = done(&mut db, run, "lead", Some(1), Outcome::Done, nothing());
    assert_eq!(answer, Ok(BlockDone::Accepted));
    let head = head(&db, &team, run).unwrap();
    assert_eq!(head.live, Some(block(&team, "master")));
    assert_eq!(head.join, None);
    let stepped: Vec<serde_json::Value> = events(&db)
        .into_iter()
        .filter(|(kind, _)| kind == "WorkflowStepped")
        .map(|(_, body)| body)
        .collect();
    let items: Vec<&serde_json::Value> = stepped[1..].iter().map(|body| &body["item"]).collect();
    assert_eq!(
        items,
        [
            &serde_json::json!(0),
            &serde_json::json!(2),
            &serde_json::json!(1)
        ]
    );
}

#[test]
fn an_empty_fan_out_steps_on_at_once() {
    let mut db = store();
    let fix = graph("fix");
    let run = start(&mut db, "fix", &Delta { sets: Vec::new() }).unwrap();
    assert_eq!(
        done(&mut db, run, "diagnose", None, Outcome::Done, nothing()),
        Ok(BlockDone::Accepted)
    );
    assert_eq!(
        head(&db, &fix, run).unwrap().live,
        Some(block(&fix, "plan"))
    );
    let output = encode_delta(&set(field(&fix, "parts"), Value::List(Vec::new())));
    let answer = done(&mut db, run, "plan", None, Outcome::Done, output);
    assert_eq!(answer, Ok(BlockDone::Accepted));
    let head = head(&db, &fix, run).unwrap();
    assert_eq!(head.live, Some(block(&fix, "review")));
    assert_eq!(head.join, None);
    let (kind, body) = events(&db).pop().unwrap();
    assert_eq!(kind, "WorkflowBlockStarted");
    assert_eq!(body["block"], "review");
    assert!(events(&db).iter().all(|(_, body)| body["block"] != "lead"));
}

#[test]
fn a_run_that_reaches_end_emits_run_ended_removes_its_head_and_frees_a_slot() {
    let mut db = store();
    let team = graph("team");
    let mut runs = Vec::new();
    for _ in 0..256 {
        runs.push(start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap());
    }
    let run = runs[0];
    let output = encode_delta(&set(field(&team, "done"), Value::Bool(true)));
    let answer = done(&mut db, run, "master", None, Outcome::Done, output);
    assert_eq!(answer, Ok(BlockDone::Accepted));
    assert!(head(&db, &team, run).is_none());
    let (kind, body) = events(&db).pop().unwrap();
    assert_eq!(kind, "WorkflowRunEnded");
    assert_eq!(body["reason"], "end");
    assert!(start(&mut db, "team", &Delta { sets: Vec::new() }).is_ok());
}

#[test]
fn a_finish_on_a_head_whose_graph_hash_differs_pauses_and_merges_nothing() {
    let mut db = store();
    let team = graph("team");
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let mut changed = head(&db, &team, run).unwrap();
    changed.graph_hash[0] ^= 1;
    put_head(&mut db, run, &changed);
    let kinds_before = kinds(&db);
    let output = encode_delta(&set(field(&team, "done"), Value::Bool(true)));
    let answer = done(&mut db, run, "master", None, Outcome::Done, output.clone());
    assert_eq!(answer, Ok(BlockDone::Stale));
    let paused = head(&db, &team, run).unwrap();
    assert_eq!(paused.paused.as_deref(), Some("workflow_graph_changed"));
    assert_eq!(paused.state, changed.state);
    assert_eq!(paused.live, changed.live);
    assert_eq!(kinds(&db), kinds_before);
    let records_before = records(&db);
    let again = done(&mut db, run, "master", None, Outcome::Done, output);
    assert_eq!(again, Ok(BlockDone::Stale));
    assert_eq!(records(&db), records_before);
}

#[test]
fn a_block_done_on_a_paused_run_is_stale() {
    let mut db = store();
    let team = graph("team");
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let mut paused = head(&db, &team, run).unwrap();
    paused.paused = Some("workflow_graph_changed".to_owned());
    put_head(&mut db, run, &paused);
    let records_before = records(&db);
    let answer = done(&mut db, run, "master", None, Outcome::Done, nothing());
    assert_eq!(answer, Ok(BlockDone::Stale));
    assert_eq!(records(&db), records_before);
}

#[test]
fn resume_skips_a_graph_changed_run_and_does_not_keep_the_tick() {
    let mut db = store();
    let team = graph("team");
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let mut paused = head(&db, &team, run).unwrap();
    paused.paused = Some("workflow_graph_changed".to_owned());
    put_head(&mut db, run, &paused);
    let records_before = records(&db);
    let still = request(&mut db, &workflow::RESUME, |host| serve::resume(host));
    assert_eq!(still, Ok(0));
    assert_eq!(records(&db), records_before);
}

#[test]
fn status_reads_the_run_and_status_of_an_unknown_run_is_refused() {
    let mut db = store();
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let view = request(&mut db, &workflow::STATUS, |host| serve::status(host, run)).unwrap();
    assert_eq!(view.run, run);
    assert_eq!(view.project, PROJECT);
    assert_eq!(view.workflow, "team");
    assert_eq!(view.block.as_deref(), Some("master"));
    let unknown = request(&mut db, &workflow::STATUS, |host| serve::status(host, 99));
    assert_eq!(unknown, Err(rejected("workflow_run_unknown")));
}

#[test]
fn start_and_cancel_are_unserved_through_the_served_table() {
    let mut db = store();
    let started = request(&mut db, &workflow::START, |host| {
        crazyagent_plugin_workflow::WORKFLOW.start(
            host,
            PROJECT.to_owned(),
            "team".to_owned(),
            nothing(),
        )
    });
    let unserved = Refusal::Failed {
        code: "capability_unserved".to_owned(),
    };
    assert_eq!(started, Err(unserved.clone()));
    let cancelled = request(&mut db, &workflow::CANCEL, |host| {
        crazyagent_plugin_workflow::WORKFLOW.cancel(host, 1)
    });
    assert_eq!(cancelled, Err(unserved));
    assert!(records(&db).is_empty());
}

#[test]
fn a_graph_name_with_a_slash_dot_or_over_43_bytes_is_refused_before_lookup() {
    let long = "a".repeat(44);
    for name in ["", "../team", "team/x", "te.am", "team ", long.as_str()] {
        let loaded = Graphs.load(PLUGIN, name.to_owned());
        assert_eq!(loaded, Err(rejected("workflow_graphs_name")), "{name:?}");
    }
    let exact = "a".repeat(43);
    assert_eq!(Graphs.load(PLUGIN, exact), Ok(None));
}

#[test]
fn a_graph_load_by_another_plugin_is_refused() {
    let loaded = Graphs.load("projects", "team".to_owned());
    assert_eq!(loaded, Err(rejected("workflow_graphs_caller")));
}

#[test]
fn a_bundled_graph_loads_with_its_sha256() {
    let loaded = Graphs.load(PLUGIN, "team".to_owned()).unwrap().unwrap();
    let bytes = crate::sdk_workflow::bundled("team").unwrap();
    assert_eq!(loaded.bytes, bytes);
    let hash: [u8; 32] = sha2::Sha256::digest(bytes).into();
    assert_eq!(loaded.hash, hash.to_vec());
    let _: workflow_graphs::LoadedGraph = loaded;
}

/// Frees the workflow plugin's emit budget again. Input: the store. Output: none.
fn budget_free(db: &Connection) {
    db.execute("DELETE FROM plugin_emit_minutes", []).unwrap();
}

/// Runs the resume tick once. Input: the store. Output: how many runs still owe events.
fn resume(db: &mut Connection) -> Result<u32, Refusal> {
    request(db, &workflow::RESUME, |host| serve::resume(host))
}

#[test]
fn a_budget_refused_step_commits_the_head_and_counts_a_gap() {
    let mut db = store();
    let team = graph("team");
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let kinds_before = kinds(&db);
    budget_spent(&db);
    let output = encode_delta(&Delta {
        sets: vec![
            (field(&team, "done"), Value::Bool(true)),
            (field(&team, "ask_before_merge"), Value::Bool(true)),
        ],
    });
    let answer = done(&mut db, run, "master", None, Outcome::Done, output);
    assert_eq!(answer, Ok(BlockDone::Accepted));
    let head = head(&db, &team, run).unwrap();
    assert_eq!(head.live, Some(block(&team, "approve")));
    assert_eq!(head.gaps, 1);
    assert_eq!(head.pending, Some(Pending::Announce));
    assert_eq!(kinds(&db), kinds_before);
    let view = request(&mut db, &workflow::STATUS, |host| serve::status(host, run)).unwrap();
    assert_eq!(view.gaps, 1);
}

#[test]
fn a_pause_mid_join_keeps_items_finished_while_pending() {
    let mut db = store();
    let team = graph("team");
    let run = fanned_out(&mut db);
    budget_spent(&db);
    for (item, gaps) in [(0, 1), (2, 2)] {
        let answer = done(&mut db, run, "lead", Some(item), Outcome::Done, nothing());
        assert_eq!(answer, Ok(BlockDone::Accepted));
        let head = head(&db, &team, run).unwrap();
        assert_eq!(head.gaps, gaps);
        assert_eq!(head.live, Some(block(&team, "leads")));
    }
    let join = head(&db, &team, run).unwrap().join.unwrap();
    assert_eq!(join.done, 0b101);
}

#[test]
fn resume_re_announces_the_unset_items_of_a_pending_join() {
    let mut db = store();
    let team = graph("team");
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    budget_spent(&db);
    let leads = Value::List(vec!["a".into(), "b".into(), "c".into()]);
    let output = encode_delta(&set(field(&team, "spawns"), leads));
    assert_eq!(
        done(&mut db, run, "master", None, Outcome::Done, output),
        Ok(BlockDone::Accepted)
    );
    assert_eq!(
        head(&db, &team, run).unwrap().pending,
        Some(Pending::Announce)
    );
    assert_eq!(
        done(&mut db, run, "lead", Some(1), Outcome::Done, nothing()),
        Ok(BlockDone::Accepted)
    );
    let before = events(&db).len();
    budget_free(&db);
    assert_eq!(resume(&mut db), Ok(0));
    let sent: Vec<serde_json::Value> = events(&db)[before..]
        .iter()
        .map(|(kind, body)| {
            assert_eq!(kind, "WorkflowBlockStarted");
            body["index"].clone()
        })
        .collect();
    assert_eq!(sent, [serde_json::json!(0), serde_json::json!(2)]);
    assert_eq!(head(&db, &team, run).unwrap().pending, None);
    assert_eq!(resume(&mut db), Ok(0));
    assert_eq!(events(&db).len(), before + 2);
}

#[test]
fn a_pending_end_emits_run_ended_on_resume_then_frees_the_slot() {
    let mut db = store();
    let team = graph("team");
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    budget_spent(&db);
    let output = encode_delta(&set(field(&team, "done"), Value::Bool(true)));
    assert_eq!(
        done(&mut db, run, "master", None, Outcome::Done, output),
        Ok(BlockDone::Accepted)
    );
    let kept = head(&db, &team, run).expect("the head waits to send its end");
    assert_eq!(kept.pending, Some(Pending::End(EndReason::End)));
    assert_eq!(kept.live, None);
    assert_eq!(kept.gaps, 1);
    assert_eq!(resume(&mut db), Ok(1));
    budget_free(&db);
    assert_eq!(resume(&mut db), Ok(0));
    assert!(head(&db, &team, run).is_none());
    let (kind, body) = events(&db).pop().unwrap();
    assert_eq!(kind, "WorkflowRunEnded");
    assert_eq!(body["gaps"], 1);
    let count = record(&db, "runs/count").unwrap();
    assert_eq!(count, 0_u64.to_le_bytes());
}

#[test]
fn runs_lists_live_runs_with_their_gaps_in_id_order() {
    let mut db = store();
    let team = graph("team");
    for _ in 0..12 {
        start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    }
    budget_spent(&db);
    let output = encode_delta(&set(field(&team, "done"), Value::Bool(false)));
    done(&mut db, 10, "master", None, Outcome::Done, output).unwrap();
    budget_free(&db);
    let first = request(&mut db, &workflow::RUNS, |host| serve::runs(host, None, 5)).unwrap();
    let ids: Vec<u64> = first.runs.iter().map(|item| item.run).collect();
    assert_eq!(ids, [1, 2, 3, 4, 5]);
    assert!(first.more);
    let rest = request(&mut db, &workflow::RUNS, |host| {
        serve::runs(host, Some(8), 64)
    })
    .unwrap();
    let ids: Vec<(u64, u32)> = rest.runs.iter().map(|item| (item.run, item.gaps)).collect();
    assert_eq!(ids, [(9, 0), (10, 1), (11, 0), (12, 0)]);
    assert!(!rest.more);
    let refused = request(&mut db, &workflow::RUNS, |host| serve::runs(host, None, 65));
    assert_eq!(refused, Err(rejected("workflow_page_limit")));
}

/// A team run whose step after the master the emit budget refused, so it owes the
/// announce of its next block. Input: the store. Output: the run.
fn pending_run(db: &mut Connection) -> u64 {
    let team = graph("team");
    let run = start(db, "team", &Delta { sets: Vec::new() }).unwrap();
    budget_spent(db);
    let output = encode_delta(&Delta {
        sets: vec![
            (field(&team, "done"), Value::Bool(true)),
            (field(&team, "ask_before_merge"), Value::Bool(true)),
        ],
    });
    done(db, run, "master", None, Outcome::Done, output).unwrap();
    budget_free(db);
    assert_eq!(
        head(db, &team, run).unwrap().pending,
        Some(Pending::Announce)
    );
    run
}

#[test]
fn the_drive_entry_resumes_a_pending_run_as_the_engine() {
    let mut db = store();
    let team = graph("team");
    let run = pending_run(&mut db);
    let grants = Grants::from_table(&BUNDLED_GRANTS, &PERMISSIONS).unwrap();
    let still = crate::sdk_workflow::resume_entry(&mut db, &grants, &AllOn, AT);
    assert_eq!(still, Ok(0));
    assert_eq!(head(&db, &team, run).unwrap().pending, None);
    let (kind, body) = events(&db).pop().unwrap();
    assert_eq!(kind, "WorkflowBlockStarted");
    assert_eq!(body["block"], "approve");
}

#[test]
fn a_poisoned_tx_log_fails_the_entry_and_commits_nothing() {
    let mut db = store();
    let team = graph("team");
    let run = pending_run(&mut db);
    let records_before = records(&db);
    let kinds_before = kinds(&db);
    let grants = Grants::from_table(&BUNDLED_GRANTS, &PERMISSIONS).unwrap();
    {
        let tx = db.transaction().unwrap();
        let log = TxLog::new(&tx, Append::Own);
        log.poison();
        let resumed = crate::sdk_workflow::resume_in(&tx, &log, &grants, &AllOn, AT);
        assert!(resumed.is_err());
        let checked = crate::sdk_workflow::commit_checked(&log).map_err(|error| error.0);
        assert_eq!(checked, Err("plugin_emit_log_poisoned".to_owned()));
    }
    assert_eq!(records(&db), records_before);
    assert_eq!(kinds(&db), kinds_before);
    assert_eq!(
        head(&db, &team, run).unwrap().pending,
        Some(Pending::Announce)
    );
}

#[test]
fn status_of_a_run_whose_graph_changed_shows_paused_and_gaps() {
    let mut db = store();
    let team = graph("team");
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let mut changed = head(&db, &team, run).unwrap();
    changed.graph_hash[0] ^= 1;
    changed.gaps = 3;
    put_head(&mut db, run, &changed);
    let view = |db: &mut Connection| {
        request(db, &workflow::STATUS, |host| serve::status(host, run)).unwrap()
    };
    let before = view(&mut db);
    assert_eq!(before.paused.as_deref(), Some("workflow_graph_changed"));
    let output = encode_delta(&set(field(&team, "done"), Value::Bool(true)));
    let answer = done(&mut db, run, "master", None, Outcome::Done, output);
    assert_eq!(answer, Ok(BlockDone::Stale));
    let after = view(&mut db);
    assert_eq!(after.run, run);
    assert_eq!(after.project, PROJECT);
    assert_eq!(after.workflow, "team");
    assert_eq!(after.block, None);
    assert_eq!(after.step, changed.step);
    assert!(after.state.is_empty());
    assert_eq!(after.paused.as_deref(), Some("workflow_graph_changed"));
    assert_eq!(after.gaps, 3);
    assert_eq!(after, before);
}

#[test]
fn a_budget_delayed_step_limit_end_keeps_its_reason() {
    let mut db = store();
    let team = graph("team");
    let run = start(&mut db, "team", &Delta { sets: Vec::new() }).unwrap();
    let mut last = head(&db, &team, run).unwrap();
    last.step = u32::from(team.steps);
    put_head(&mut db, run, &last);
    budget_spent(&db);
    let output = encode_delta(&set(field(&team, "done"), Value::Bool(true)));
    assert_eq!(
        done(&mut db, run, "master", None, Outcome::Done, output),
        Ok(BlockDone::Accepted)
    );
    let kept = head(&db, &team, run).expect("the head waits to send its end");
    assert_eq!(kept.pending, Some(Pending::End(EndReason::StepLimit)));
    budget_free(&db);
    assert_eq!(resume(&mut db), Ok(0));
    assert!(head(&db, &team, run).is_none());
    let (kind, body) = events(&db).pop().unwrap();
    assert_eq!(kind, "WorkflowRunEnded");
    assert_eq!(body["reason"], "workflow_step_limit");
    assert_eq!(body["gaps"], 1);
}

/// A team run whose end the emit budget delayed, its head then written back with a changed
/// graph hash and the given pause reason. Inputs: the store and the pause reason. Output:
/// the run.
fn pending_end_on_a_changed_graph(db: &mut Connection, paused: Option<&str>) -> u64 {
    let team = graph("team");
    let run = start(db, "team", &Delta { sets: Vec::new() }).unwrap();
    budget_spent(db);
    let output = encode_delta(&set(field(&team, "done"), Value::Bool(true)));
    assert_eq!(
        done(db, run, "master", None, Outcome::Done, output),
        Ok(BlockDone::Accepted)
    );
    let mut changed = head(db, &team, run).unwrap();
    assert_eq!(changed.pending, Some(Pending::End(EndReason::End)));
    changed.graph_hash[0] ^= 1;
    changed.paused = paused.map(str::to_owned);
    put_head(db, run, &changed);
    budget_free(db);
    run
}

/// Checks a run's delayed end went out on resume and freed its slot. Inputs: the store and
/// the run. Output: none.
fn ended_and_freed(db: &mut Connection, run: u64) {
    let team = graph("team");
    assert_eq!(resume(db), Ok(0));
    assert!(head(db, &team, run).is_none());
    let (kind, body) = events(db).pop().unwrap();
    assert_eq!(kind, "WorkflowRunEnded");
    assert_eq!(body["reason"], "end");
    assert_eq!(body["gaps"], 1);
    assert_eq!(record(db, "runs/count").unwrap(), 0_u64.to_le_bytes());
    assert_eq!(resume(db), Ok(0));
}

#[test]
fn a_pending_end_whose_graph_changed_still_ends_on_resume_and_frees_the_slot() {
    let mut db = store();
    let run = pending_end_on_a_changed_graph(&mut db, None);
    ended_and_freed(&mut db, run);
}

#[test]
fn a_pending_end_paused_as_graph_changed_still_ends_on_resume() {
    let mut db = store();
    let run = pending_end_on_a_changed_graph(&mut db, Some("workflow_graph_changed"));
    ended_and_freed(&mut db, run);
}
