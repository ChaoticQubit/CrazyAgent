use super::{STORE_BUSY, resume, write};
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;
use crate::tick::{Job, Tick, resume_job};
use bus_gateway::{AllOn, Switches};
use crazyagent_plugin_workflow::{
    Caller, Delta, Pending, Value, decode_head, encode_delta, encode_head, serve,
};
use rusqlite::Connection;
use sdk::generated::envelope::workflow::{WorkflowBlockStartedStored, WorkflowRunEndedStored};
use sdk::generated::storage;
use sdk::generated::workflow::{self, BlockDone, Outcome};
use std::sync::Arc;

/// The rows of the recovery banner, retry and dismiss.
mod recovery;

/// A fresh host store. Output: its folder, its writer and a serving flag.
fn rig() -> (tempfile::TempDir, Connection, Arc<Serving>) {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    (root, db, Arc::new(Serving::new()))
}

/// Starts a bundled workflow through the host. Inputs: the store, the flag, the name and
/// the start input. Output: the run.
fn start(db: &mut Connection, serving: &Arc<Serving>, name: &str, input: Vec<u8>) -> u64 {
    write(db, &AllOn, serving, &workflow::START, |host| {
        serve::start(host, "p1".to_owned(), name.to_owned(), input)
    })
    .expect("the run starts")
}

/// The logged events of one stored kind, decoded. Inputs: the store and the kind's end.
/// Output: the events in order.
fn events<T: serde::de::DeserializeOwned>(db: &Connection, kind: &str) -> Vec<T> {
    db.prepare("SELECT body FROM state_log WHERE kind = ?1 ORDER BY seq")
        .unwrap()
        .query_map([kind], |row| row.get::<_, Vec<u8>>(0))
        .unwrap()
        .map(|body| sdk::event_decode(&body.unwrap()).unwrap())
        .collect()
}

/// The block announcements logged. Input: the store. Output: them.
fn announced(db: &Connection) -> Vec<WorkflowBlockStartedStored> {
    events(db, "plugin.workflow.WorkflowBlockStarted")
}

/// Finishes an announced block with an empty delta. Inputs: the store, the flag and the
/// announcement. Output: the runtime's answer.
fn finish(
    db: &mut Connection,
    serving: &Arc<Serving>,
    started: &WorkflowBlockStartedStored,
    outcome: Outcome,
) -> BlockDone {
    write(db, &AllOn, serving, &workflow::BLOCK_DONE, |host| {
        serve::block_done(
            host,
            started.run,
            started.step,
            started.block.clone(),
            started.index,
            outcome,
            encode_delta(&Delta { sets: Vec::new() }),
            Caller::Plugin,
        )
    })
    .expect("the block finishes")
}

/// The start input of research over two kinds. Output: it.
fn two_kinds() -> Vec<u8> {
    let kinds = vec!["market_research".to_owned(), "design_research".to_owned()];
    encode_delta(&Delta {
        sets: vec![(0, Value::List(kinds))],
    })
}

/// Research starts through the host, announces one researcher per kind and ends when both
/// have finished.
#[test]
fn research_runs_to_its_end_through_the_host() {
    let (_root, mut db, serving) = rig();
    let run = start(&mut db, &serving, "research", two_kinds());
    let started = announced(&db);
    assert_eq!(started.len(), 2);
    for block in &started {
        assert_eq!((block.run, block.block.as_str()), (run, "researcher"));
        assert_eq!(
            finish(&mut db, &serving, block, Outcome::Done),
            BlockDone::Accepted
        );
    }
    let ended: Vec<WorkflowRunEndedStored> = events(&db, "plugin.workflow.WorkflowRunEnded");
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].reason, "end");
}

/// Planning, team and fix each start through the host and announce their first block.
#[test]
fn every_other_bundled_workflow_starts_through_the_host() {
    let (_root, mut db, serving) = rig();
    for name in ["planning", "team", "fix"] {
        let run = start(
            &mut db,
            &serving,
            name,
            encode_delta(&Delta { sets: Vec::new() }),
        );
        assert!(
            announced(&db).iter().any(|block| block.run == run),
            "{name}"
        );
    }
}

/// Leaves a run owing its announce, as a step the emit budget refused does.
fn owe_announce(db: &mut Connection, serving: &Arc<Serving>, run: u64) {
    write(db, &AllOn, serving, &workflow::BLOCK_DONE, |host| {
        let key = format!("run/{run:020}");
        let bytes = storage::get(host, key.clone())?.expect("the run has a head");
        let graph = crate::workflow_graphs::read_graph(crate::workflow_graphs::BUNDLED[3].1)
            .and_then(|bytes| crazyagent_plugin_workflow::decode_graph(&bytes))
            .expect("planning reads");
        let mut head = decode_head(&graph, &bytes).expect("the head decodes");
        head.pending = Some(Pending::Announce);
        storage::put(host, key, encode_head(&head).expect("the head encodes"))
    })
    .expect("the head is written");
}

/// The host tick's resume job sends what a run owes once, and nothing on the next tick.
#[test]
fn the_tick_resumes_a_run_once() {
    let (root, mut db, serving) = rig();
    let run = start(
        &mut db,
        &serving,
        "planning",
        encode_delta(&Delta { sets: Vec::new() }),
    );
    owe_announce(&mut db, &serving, run);
    let writer = store::open(root.path()).unwrap();
    let switches = HostSwitches::load(&writer);
    let tick = Tick::new(Job::new("prune", || Ok(()))).with(resume_job(
        writer,
        switches,
        Arc::clone(&serving),
    ));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    for round in 0..2 {
        runtime.block_on(tick.once(|name, code| panic!("{name} {code}")));
        assert_eq!(announced(&db).len(), 2, "round {round}");
    }
}

/// A switched-off workflow plugin resumes nothing.
#[test]
fn an_off_workflow_plugin_resumes_nothing() {
    struct Off;
    impl Switches for Off {
        fn is_on(&self, _plugin: &str) -> bool {
            false
        }
    }
    let (_root, mut db, serving) = rig();
    let run = start(
        &mut db,
        &serving,
        "planning",
        encode_delta(&Delta { sets: Vec::new() }),
    );
    owe_announce(&mut db, &serving, run);
    assert_eq!(resume(&mut db, &Off, &serving), Ok(0));
    assert_eq!(announced(&db).len(), 1);
}

/// A store another writer holds ends a resume without an error and leaves the run owing.
#[test]
fn a_busy_store_is_left_for_the_next_tick() {
    let (root, mut db, serving) = rig();
    let run = start(
        &mut db,
        &serving,
        "planning",
        encode_delta(&Delta { sets: Vec::new() }),
    );
    owe_announce(&mut db, &serving, run);
    let holder = store::open(root.path()).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    db.busy_timeout(std::time::Duration::from_millis(1))
        .unwrap();
    assert_eq!(resume(&mut db, &AllOn, &serving), Ok(0));
    let refused = write(&mut db, &AllOn, &serving, &workflow::RESUME, |_| Ok(()));
    assert!(format!("{refused:?}").contains(STORE_BUSY));
    holder.execute_batch("ROLLBACK").unwrap();
    assert_eq!(announced(&db).len(), 1);
}
