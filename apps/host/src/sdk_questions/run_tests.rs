use super::*;
use crate::gateway::HostRefusals;
use crate::sdk_emit::HostEmits;
use crate::sdk_emit::tests::{body, logged, passing, store as log_store};
use crate::sdk_storage::StorageCaps;
use bus_gateway::{AllOn, Gateway, Grants};
use crazyagent_plugin_workflow::{
    Block, BlockKind, END, Edge, FieldSpec, Graph, Kind, Merge, START, STEPS_DEFAULT, When,
    encode_delta, encode_graph, serve,
};
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use rusqlite::{Connection, Transaction};
use sdk::Capability;
use sdk::generated::workflow::{self, Outcome, RunView};
use sdk::generated::workflow_graphs::{self, LoadedGraph};
use sdk_host::{Bound, Providers};

/// The block index of the work before the question.
const WRITE: u8 = 0;
/// The block index of the question.
const APPROVE: u8 = 1;
/// The block index of the work after the question.
const SHIP: u8 = 2;

/// Serves one graph to every load.
pub(super) struct OneGraph(pub(super) Graph);

impl workflow_graphs::Provide for OneGraph {
    fn load(&self, _: &'static str, _: String) -> Result<Option<LoadedGraph>, Refusal> {
        Ok(Some(LoadedGraph {
            bytes: encode_graph(&self.0),
            hash: vec![9; 32],
        }))
    }
}

/// A graph that writes, asks the owner, then ships, whatever the question's outcome.
/// Input: the block the run starts on, `WRITE` or `APPROVE`. Output: the graph.
pub(super) fn approval(first: u8) -> Graph {
    let text = |name: &str| FieldSpec {
        name: name.into(),
        kind: Kind::Text,
        merge: Merge::Replace,
    };
    let edge = |from, to| Edge {
        from,
        to,
        when: When::Always,
    };
    let agent = |name: &str| Block {
        name: name.into(),
        kind: BlockKind::Agent {
            role: "lead".into(),
        },
    };
    let order = match first {
        WRITE => [WRITE, APPROVE, SHIP],
        _ => [APPROVE, WRITE, SHIP],
    };
    let edges = vec![
        edge(START, order[0]),
        edge(order[0], order[1]),
        edge(order[1], order[2]),
        edge(order[2], END),
    ];
    Graph {
        name: "fix".into(),
        steps: STEPS_DEFAULT,
        fields: vec![text("picked"), text("note")],
        blocks: vec![
            agent("write"),
            Block {
                name: "approve".into(),
                kind: BlockKind::AskOwner {
                    question: "Land these changes?".into(),
                    options: vec!["Land".into(), "Hold".into()],
                    into: 0,
                    comment_into: Some(1),
                },
            },
            agent("ship"),
        ],
        edges,
    }
}

/// A store with the log, namespace and questions tables. Output: its folder and connection.
pub(super) fn store() -> (tempfile::TempDir, Connection) {
    let (temp, db) = log_store();
    kernel_storage::questions::initialize(&db).unwrap();
    (temp, db)
}

/// Runs one exported call of the workflow plugin as one request on the real gateway with
/// the bundled grants. Inputs: the store, the graph, the capability acted for and the call.
/// Output: the call's result.
pub(super) fn flow<T>(
    db: &mut Connection,
    graph: &Graph,
    capability: &'static Capability,
    act: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let tx = db.transaction().expect("the request opens");
    let result = {
        let log = HostLog::writing(&tx, passing(), body);
        let storage = StorageCaps::new(&log, 5_000);
        let graphs = OneGraph(graph.clone());
        let questions = QuestionsCaps::new(&log, 5_000);
        let no_floor = |_: &Transaction<'_>| Ok(None);
        let sink = HostEmits::new(&log, 5_000, &no_floor);
        let grants =
            Grants::from_table(&BUNDLED_GRANTS, &PERMISSIONS).expect("the bundled grants build");
        let refusals = HostRefusals::new();
        let gateway = Gateway::new(&grants, &refusals, &AllOn).with_emits(&sink);
        let providers = Providers {
            storage: &storage,
            workflow_graphs: &graphs,
            questions: &questions,
            ..Providers::NONE
        };
        let result = gateway.bind_for(WORKFLOW, capability, |caller| {
            act(&Bound::new(caller, &providers))
        });
        log.healthy().expect("the request's log stays healthy");
        result
    };
    match result.is_ok() {
        true => tx.commit().expect("the request commits"),
        false => drop(tx),
    }
    result
}

/// Starts a run of a graph. Inputs: the store and the graph. Output: the run.
pub(super) fn begin(db: &mut Connection, graph: &Graph) -> Result<u64, Refusal> {
    let nothing = encode_delta(&crazyagent_plugin_workflow::Delta { sets: Vec::new() });
    flow(db, graph, &workflow::START, |host| {
        serve::start(host, "proj".into(), graph.name.clone(), nothing)
    })
}

/// A run's status. Inputs: the store, the graph and the run. Output: it.
pub(super) fn status(db: &mut Connection, graph: &Graph, run: u64) -> RunView {
    flow(db, graph, &workflow::STATUS, |host| {
        serve::status(host, run)
    })
    .expect("the status reads")
}

/// Starts a run and finishes its first block, so it lands on the question. Inputs: the store
/// and the graph. Output: the run.
pub(super) fn waiting(db: &mut Connection, graph: &Graph) -> u64 {
    let run = begin(db, graph).expect("the run starts");
    let step = status(db, graph, run).step;
    let nothing = encode_delta(&crazyagent_plugin_workflow::Delta { sets: Vec::new() });
    flow(db, graph, &workflow::BLOCK_DONE, |host| {
        serve::block_done(
            host,
            run,
            step,
            "write".into(),
            None,
            Outcome::Done,
            nothing,
            crazyagent_plugin_workflow::Caller::Plugin,
        )
    })
    .expect("the block finishes");
    run
}

/// Every question of the project. Input: the store. Output: them.
pub(super) fn asked(db: &Connection) -> Vec<store::Question> {
    store::page(db, "proj", None).unwrap().items
}

#[test]
fn a_run_that_lands_on_ask_owner_waits_on_a_listed_question() {
    let graph = approval(WRITE);
    let (_temp, mut db) = store();
    let run = waiting(&mut db, &graph);
    let asked = asked(&db);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].asker, format!("workflow:{run}.fix"));
    assert_eq!(asked[0].question, "Land these changes?");
    assert_eq!(asked[0].options, ["Land", "Hold"]);
    assert_eq!(asked[0].recommended, None);
    assert_eq!(
        status(&mut db, &graph, run).block.as_deref(),
        Some("approve")
    );
    assert!(
        logged(&db)
            .iter()
            .any(|event| event.1 == "plugin.questions.QuestionAsked")
    );
}

#[test]
fn a_full_project_fails_the_block_and_the_run_follows_its_edge() {
    let graph = approval(WRITE);
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    for at in 0..store::PENDING_PER_PROJECT_MAX {
        let new = store::NewQuestion {
            project: "proj".into(),
            key: "k".into(),
            question: "Go on?".into(),
            kind: store::Kind::Text,
            options: Vec::new(),
            recommended: None,
            context: None,
        };
        store::ask(&tx, &format!("agent:{at}"), &new, 1).unwrap();
    }
    tx.commit().unwrap();
    let run = waiting(&mut db, &graph);
    assert_eq!(status(&mut db, &graph, run).block.as_deref(), Some("ship"));
    assert_eq!(
        store::pending_count(&db, "proj").map(i64::from).unwrap(),
        store::PENDING_PER_PROJECT_MAX
    );
}

#[test]
fn a_start_whose_first_question_is_refused_starts_no_run() {
    let mut graph = approval(APPROVE);
    let BlockKind::AskOwner { options, .. } = &mut graph.blocks[usize::from(APPROVE)].kind else {
        unreachable!();
    };
    *options = vec!["Land".into(), "Land".into()];
    let (_temp, mut db) = store();
    let refused = begin(&mut db, &graph);
    assert_eq!(
        refused,
        Err(Refusal::Rejected {
            code: "questions_ask_invalid".into()
        })
    );
    assert!(logged(&db).is_empty());
}
