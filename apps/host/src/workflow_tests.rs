use crate::gateway::HostRefusals;
use crate::sdk_emit::HostEmits;
use crate::sdk_storage::{HostLog, StorageCaps};
use bus_gateway::{AllOn, Gateway, Grants};
use crazyagent_plugin_workflow::{
    ASK_OPTION_BYTES_MAX, Answer, Block, BlockKind, Caller, DELTA_BYTES_MAX, Delta, END, Edge,
    Event, FAN_OUT_ITEM_BYTES_MAX, FieldSpec, Graph, Head, Kind, LIST_ITEMS_MAX, Merge,
    NAME_BYTES_MAX, NOT_LIVE, Outcome, START, STATE_BYTES_MAX, STEPS_DEFAULT, Value, When,
    decode_delta, encode_answer, encode_delta, finish, start, validate,
};
use crazyagent_plugin_workflow::{encode_graph, serve};
use kernel_common::names::ENGINE_DATABASE;
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use kernel_storage::StorageError;
use kernel_storage::namespace;
use kernel_storage::plugin_emits;
use rusqlite::{Connection, Transaction};
use sdk::generated::envelope::workflow::WorkflowSteppedStored;
use sdk::generated::workflow::{self, BlockDone, Outcome as SteppedOutcome, WorkflowStepped};
use sdk::generated::workflow_graphs::{self, LoadedGraph};
use sdk::{Capability, Refusal};
use sdk_host::{Bound, Providers};

/// The bytes an encoded delta of one Text set takes beside the text itself: the set count,
/// the field index, the value tag and the text length.
const DELTA_TEXT_HEADER: usize = 10;

/// The largest owner answer comment the 2.4.4 questions store keeps.
const ANSWER_BYTES_MAX: usize = 4_096;

/// The field the check block writes and the loop edge reads.
const PASSED: u8 = 0;
/// The field counting attempts, so the loop edge stops after three.
const ATTEMPTS: u8 = 1;
/// The block the run announces twice, once before and once after the check.
const IMPLEMENT: u8 = 0;
/// The check block the run waits on between the two implement announces.
const CHECK: u8 = 1;
/// The Text field the one block of the bound graph writes.
const NOTE_TEXT: u8 = 0;
/// The one block of the bound graph.
const WRITE: u8 = 0;
/// The field the owner question's picked option goes to.
const PICKED: u8 = 0;
/// The field the owner's comment goes to.
const COMMENT: u8 = 1;
/// The owner question block of the answer graph.
const ASK: u8 = 0;
/// The plugin id the workflow runtime serves under.
const WORKFLOW_PLUGIN: &str = "workflow";
/// The time the gateway row's requests run at: minute 1,000.
const GATEWAY_AT: u64 = 1_000 * 60_000;
/// The kind the log stores a workflow checkpoint under.
const STEPPED_STORED: &str = "plugin.workflow.WorkflowStepped";
/// The graph hash every row's head carries.
const HASH: [u8; 32] = [9; 32];
/// The List field the fan-out block of the fan-out graph runs over.
const SPAWNS: u8 = 0;
/// The fan-out block of the fan-out graph.
const SPREAD: u8 = 0;
/// The block the fan-out announces once per item.
const LEAD: u8 = 1;
/// The kind the log stores a workflow announce under.
const BLOCK_STARTED_STORED: &str = "plugin.workflow.WorkflowBlockStarted";
/// The encoded bytes of a start input holding the widest fan-out list: the set count, the
/// field index, the value tag, the item count and 64 items of 200 bytes with their lengths.
const WIDEST_LIST_BYTES: usize = 13_066;

/// A graph that announces implement, then check, then implement again while the check has
/// not passed, so one block is the live block at two different steps.
/// Output: the graph.
fn loop_graph() -> Graph {
    Graph {
        name: "loop".into(),
        steps: STEPS_DEFAULT,
        fields: vec![
            FieldSpec {
                name: "passed".into(),
                kind: Kind::Bool,
                merge: Merge::Replace,
            },
            FieldSpec {
                name: "attempts".into(),
                kind: Kind::U64,
                merge: Merge::Sum,
            },
        ],
        blocks: vec![
            Block {
                name: "implement".into(),
                kind: BlockKind::Agent {
                    role: "lead".into(),
                },
            },
            Block {
                name: "check".into(),
                kind: BlockKind::Check {
                    profile: "project.default".into(),
                },
            },
        ],
        edges: vec![
            Edge {
                from: START,
                to: IMPLEMENT,
                when: When::Always,
            },
            Edge {
                from: IMPLEMENT,
                to: CHECK,
                when: When::Always,
            },
            Edge {
                from: CHECK,
                to: IMPLEMENT,
                when: When::And(vec![When::IsFalse(PASSED), When::Lt(ATTEMPTS, 3)]),
            },
            Edge {
                from: CHECK,
                to: END,
                when: When::IsTrue(PASSED),
            },
        ],
    }
}

/// Starts a run of a graph with no input. Input: the graph. Output: its head.
fn started(graph: &Graph) -> Head {
    start(graph, HASH, "proj".into(), &Delta { sets: Vec::new() })
        .expect("the run starts")
        .0
        .expect("the run waits on its first block")
}

/// An encoded delta that sets nothing. Output: the bytes.
fn nothing() -> Vec<u8> {
    encode_delta(&Delta { sets: Vec::new() })
}

/// An encoded delta that sets the passed field. Input: the value. Output: the bytes.
fn passed(value: bool) -> Vec<u8> {
    encode_delta(&Delta {
        sets: vec![(PASSED, Value::Bool(value))],
    })
}

/// Finishes a block of a run as the engine, done with its output. Inputs: the graph, the
/// head, the step the finish names, the block and the encoded output.
/// Output: the new head and events, or the refusal code.
fn done(
    graph: &Graph,
    head: &Head,
    step: u32,
    block: u8,
    output: &[u8],
) -> Result<(Option<Head>, Vec<Event>), &'static str> {
    finish(
        graph,
        head,
        step,
        block,
        None,
        Outcome::Done,
        output,
        Caller::Engine,
    )
}

/// Steps a run to its second implement announce. Input: the graph. Output: the head waiting
/// on that announce, and the step the first implement announce carried.
fn looped(graph: &Graph) -> (Head, u32) {
    let first = started(graph);
    let stale = first.step;
    let (head, _) = done(graph, &first, stale, IMPLEMENT, &nothing()).expect("implement finishes");
    let head = head.expect("the run waits on the check");
    assert_eq!(head.live, Some(CHECK));
    let (head, _) =
        done(graph, &head, head.step, CHECK, &passed(false)).expect("the check finishes");
    let head = head.expect("the run loops back to implement");
    assert_eq!(head.live, Some(IMPLEMENT));
    assert!(head.step > stale, "the second announce is at a later step");
    (head, stale)
}

#[test]
fn a_finish_at_the_step_the_run_stands_at_steps_the_run_on() {
    let graph = loop_graph();
    let (head, _) = looped(&graph);
    let (next, events) =
        done(&graph, &head, head.step, IMPLEMENT, &nothing()).expect("the finish is accepted");
    assert_eq!(
        next.expect("the run waits on the check again").live,
        Some(CHECK)
    );
    assert!(matches!(
        events[0],
        Event::Stepped {
            block: IMPLEMENT,
            ..
        }
    ));
}

#[test]
fn a_finish_at_an_earlier_announce_of_the_live_block_is_not_live() {
    let graph = loop_graph();
    let (head, stale) = looped(&graph);
    assert_eq!(
        done(&graph, &head, stale, IMPLEMENT, &nothing()).err(),
        Some(NOT_LIVE)
    );
}

#[test]
fn a_finish_at_a_step_the_run_has_not_reached_is_not_live() {
    let graph = loop_graph();
    let (head, _) = looped(&graph);
    assert_eq!(
        done(&graph, &head, head.step + 1, IMPLEMENT, &nothing()).err(),
        Some(NOT_LIVE)
    );
}

#[test]
fn a_finish_naming_a_block_the_run_does_not_wait_on_is_not_live() {
    let graph = loop_graph();
    let (head, _) = looped(&graph);
    assert_eq!(
        done(&graph, &head, head.step, CHECK, &nothing()).err(),
        Some(NOT_LIVE)
    );
}

/// A graph of one block writing one Text field, so one delta carries the whole bound.
/// Output: the graph.
fn note_graph() -> Graph {
    Graph {
        name: "note".into(),
        steps: STEPS_DEFAULT,
        fields: vec![FieldSpec {
            name: "note".into(),
            kind: Kind::Text,
            merge: Merge::Replace,
        }],
        blocks: vec![Block {
            name: "write".into(),
            kind: BlockKind::Agent {
                role: "lead".into(),
            },
        }],
        edges: vec![
            Edge {
                from: START,
                to: WRITE,
                when: When::Always,
            },
            Edge {
                from: WRITE,
                to: END,
                when: When::Always,
            },
        ],
    }
}

/// A graph of one owner question whose answer goes to a Text field and whose comment goes
/// to another. Output: the graph.
fn ask_graph() -> Graph {
    Graph {
        name: "ask".into(),
        steps: STEPS_DEFAULT,
        fields: vec![
            FieldSpec {
                name: "picked".into(),
                kind: Kind::Text,
                merge: Merge::Replace,
            },
            FieldSpec {
                name: "note".into(),
                kind: Kind::Text,
                merge: Merge::Replace,
            },
        ],
        blocks: vec![Block {
            name: "approve".into(),
            kind: BlockKind::AskOwner {
                question: "ship it?".into(),
                options: vec![
                    "y".repeat(ASK_OPTION_BYTES_MAX),
                    "n".repeat(ASK_OPTION_BYTES_MAX),
                ],
                into: PICKED,
                comment_into: Some(COMMENT),
            },
        }],
        edges: vec![
            Edge {
                from: START,
                to: ASK,
                when: When::Always,
            },
            Edge {
                from: ASK,
                to: END,
                when: When::Always,
            },
        ],
    }
}

/// A delta setting the note field to a text of a length. Input: the length. Output: the
/// delta, encoding to that length plus the delta header.
fn note_delta(bytes: usize) -> Delta {
    Delta {
        sets: vec![(NOTE_TEXT, Value::Text("x".repeat(bytes)))],
    }
}

/// An encoded delta setting the note field to a text of a length. Input: the length.
/// Output: the bytes, that length plus the delta header.
fn note_of(bytes: usize) -> Vec<u8> {
    encode_delta(&note_delta(bytes))
}

#[test]
fn a_checkpoint_of_the_largest_delta_fits_the_event_body() {
    let body = WorkflowStepped {
        run: u64::MAX,
        step: u32::MAX,
        block: "b".repeat(NAME_BYTES_MAX),
        outcome: SteppedOutcome::Refused,
        item: Some(u16::MAX),
        delta: sdk::wire::encode_bytes(&vec![u8::MAX; DELTA_BYTES_MAX]),
    };
    let length = sdk::event_body(&body).len();
    assert!(
        length <= sdk::EMIT_BODY_BYTES_MAX,
        "the widest checkpoint body is {length} bytes, over {}",
        sdk::EMIT_BODY_BYTES_MAX
    );
}

#[test]
fn a_block_output_at_the_delta_bound_steps_and_one_byte_more_is_refused() {
    let graph = note_graph();
    assert_eq!(validate(&graph), Ok(()));
    let head = started(&graph);
    let at_bound = note_of(DELTA_BYTES_MAX - DELTA_TEXT_HEADER);
    assert_eq!(at_bound.len(), DELTA_BYTES_MAX);
    let (next, events) =
        done(&graph, &head, head.step, WRITE, &at_bound).expect("the block finishes");
    assert_eq!(next, None, "the run ends after its one block");
    let carried: Vec<&Vec<u8>> = events
        .iter()
        .filter_map(|event| match event {
            Event::Stepped { delta, .. } => Some(delta),
            _ => None,
        })
        .collect();
    assert_eq!(carried, vec![&at_bound]);
    let over = note_of(DELTA_BYTES_MAX - DELTA_TEXT_HEADER + 1);
    assert_eq!(over.len(), DELTA_BYTES_MAX + 1);
    assert_eq!(
        done(&graph, &head, head.step, WRITE, &over).err(),
        Some("workflow_codec_bounds")
    );
}

#[test]
fn an_owner_answer_with_a_4096_byte_comment_and_a_200_byte_option_is_accepted() {
    let graph = ask_graph();
    assert_eq!(validate(&graph), Ok(()));
    let head = started(&graph);
    let comment = "c".repeat(ANSWER_BYTES_MAX);
    let answer = encode_answer(&Answer {
        pick: 0,
        comment: Some(comment.clone()),
    });
    let (next, events) = finish(
        &graph,
        &head,
        head.step,
        ASK,
        None,
        Outcome::Done,
        &answer,
        Caller::Engine,
    )
    .expect("the owner's answer is accepted");
    assert_eq!(next, None, "the run ends after its one block");
    let Some(Event::Stepped { delta, .. }) = events.first() else {
        panic!("the finish carries a checkpoint");
    };
    assert!(
        delta.len() <= DELTA_BYTES_MAX,
        "the answer delta is {} bytes, over {DELTA_BYTES_MAX}",
        delta.len()
    );
    assert_eq!(
        decode_delta(&graph, delta).expect("the checkpoint delta decodes"),
        Delta {
            sets: vec![
                (PICKED, Value::Text("y".repeat(ASK_OPTION_BYTES_MAX))),
                (COMMENT, Value::Text(comment)),
            ],
        }
    );
}

/// A graphs provider over one graph, since the host serves no graphs of its own.
struct OneGraph(Graph);

impl workflow_graphs::Provide for OneGraph {
    fn load(&self, _caller: &'static str, _name: String) -> Result<Option<LoadedGraph>, Refusal> {
        Ok(Some(LoadedGraph {
            bytes: encode_graph(&self.0),
            hash: HASH.to_vec(),
        }))
    }
}

/// A host store at revision 0 with the namespace and emit tables. Output: its folder and
/// its connection.
fn gateway_store() -> (tempfile::TempDir, Connection) {
    let temp = tempfile::tempdir().expect("the row's folder opens");
    let db = Connection::open(temp.path().join(ENGINE_DATABASE)).expect("the row's store opens");
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
         INSERT INTO state VALUES (1, 0);
         CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);",
    )
    .expect("the row's tables build");
    namespace::initialize(&db).expect("the namespace tables build");
    plugin_emits::initialize(&db).expect("the budget tables build");
    (temp, db)
}

/// The `events` body a row's write publishes. Input: the revision. Output: the text.
fn row_body(revision: u64) -> Result<String, StorageError> {
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"row-{revision}","client_id":"row"}}"#
    ))
}

/// Runs one call of the workflow plugin as one request on the real gateway, its storage
/// provider and its emit sink sharing the request's log. Inputs: the store, the graph the
/// run loads, the capability the call acts for and the call. Output: the call's result.
fn request<T>(
    db: &mut Connection,
    graph: &Graph,
    capability: &'static Capability,
    act: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let tx = db.transaction().expect("the request opens");
    let result = {
        let log = HostLog::writing(&tx, Box::new(|_| Ok(())), row_body);
        let storage = StorageCaps::new(&log, GATEWAY_AT);
        let graphs = OneGraph(graph.clone());
        let no_floor = |_: &Transaction<'_>| Ok(None);
        let sink = HostEmits::new(&log, GATEWAY_AT, &no_floor);
        let grants =
            Grants::from_table(&BUNDLED_GRANTS, &PERMISSIONS).expect("the bundled grants build");
        let refusals = HostRefusals::new();
        let gateway = Gateway::new(&grants, &refusals, &AllOn).with_emits(&sink);
        let providers = Providers {
            storage: &storage,
            workflow_graphs: &graphs,
            ..Providers::NONE
        };
        let result = gateway.bind_for(WORKFLOW_PLUGIN, capability, |caller| {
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

/// Every logged event as its kind and body, in seq order. Input: the store. Output: them.
fn logged(db: &Connection) -> Vec<(String, Vec<u8>)> {
    db.prepare("SELECT kind, body FROM state_log ORDER BY seq")
        .expect("the log reads")
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("the log rows read")
        .map(Result::unwrap)
        .collect()
}

#[test]
fn the_largest_accepted_delta_emits_its_checkpoint_through_the_gateway() {
    let graph = note_graph();
    let (_temp, mut db) = gateway_store();
    let run = request(&mut db, &graph, &workflow::START, |host| {
        serve::start(host, "proj".to_owned(), graph.name.clone(), nothing())
    })
    .expect("the run starts");
    let step = request(&mut db, &graph, &workflow::STATUS, |host| {
        serve::status(host, run)
    })
    .expect("the run's status reads")
    .step;
    let output = note_of(DELTA_BYTES_MAX - DELTA_TEXT_HEADER);
    assert_eq!(output.len(), DELTA_BYTES_MAX);
    let answer = request(&mut db, &graph, &workflow::BLOCK_DONE, |host| {
        serve::block_done(
            host,
            run,
            step,
            "write".to_owned(),
            None,
            SteppedOutcome::Done,
            output.clone(),
            Caller::Plugin,
        )
    })
    .expect("the gateway takes the checkpoint");
    assert_eq!(answer, BlockDone::Accepted);
    let bodies: Vec<Vec<u8>> = logged(&db)
        .into_iter()
        .filter(|(kind, _)| kind == STEPPED_STORED)
        .map(|(_, body)| body)
        .collect();
    assert_eq!(bodies.len(), 1, "one checkpoint is stored");
    assert!(bodies[0].len() <= sdk::EMIT_BODY_BYTES_MAX);
    let stored: WorkflowSteppedStored =
        sdk::event_decode(&bodies[0]).expect("the stored checkpoint decodes");
    assert_eq!(
        sdk::wire::decode_bytes(&stored.delta).expect("the stored delta is base64"),
        output
    );
}

/// The `Rejected` refusal of a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// A graph whose start edge reaches a fan-out over its one List field, so a start input
/// alone announces one block per item. Output: the graph.
fn fan_out_graph() -> Graph {
    Graph {
        name: "fan".into(),
        steps: STEPS_DEFAULT,
        fields: vec![FieldSpec {
            name: "spawns".into(),
            kind: Kind::List,
            merge: Merge::Replace,
        }],
        blocks: vec![
            Block {
                name: "spread".into(),
                kind: BlockKind::FanOut {
                    over: SPAWNS,
                    block: LEAD,
                },
            },
            Block {
                name: "lead".into(),
                kind: BlockKind::Agent {
                    role: "lead".into(),
                },
            },
        ],
        edges: vec![
            Edge {
                from: START,
                to: SPREAD,
                when: When::Always,
            },
            Edge {
                from: SPREAD,
                to: END,
                when: When::Always,
            },
        ],
    }
}

/// A delta setting the fan-out list to the most items of the widest item size. Output: it.
fn widest_list() -> Delta {
    Delta {
        sets: vec![(
            SPAWNS,
            Value::List(vec!["i".repeat(FAN_OUT_ITEM_BYTES_MAX); LIST_ITEMS_MAX]),
        )],
    }
}

#[test]
fn a_start_input_above_the_delta_bound_starts_the_run() {
    let graph = fan_out_graph();
    assert_eq!(validate(&graph), Ok(()));
    let input = widest_list();
    let encoded = encode_delta(&input);
    assert_eq!(encoded.len(), WIDEST_LIST_BYTES);
    assert!(
        encoded.len() > DELTA_BYTES_MAX,
        "the widest fan-out list is over the checkpoint delta bound"
    );
    let (head, events) = start(&graph, HASH, "proj".into(), &input).expect("the run starts");
    let announced = events
        .iter()
        .filter(|event| matches!(event, Event::BlockStarted { .. }))
        .count();
    assert_eq!(announced, LIST_ITEMS_MAX, "one announce per fan-out item");
    assert_eq!(events.len(), 1 + LIST_ITEMS_MAX);
    assert_eq!(
        head.expect("the run waits on its fan-out")
            .join
            .expect("the fan-out joins its items")
            .items,
        64
    );
    let (_temp, mut db) = gateway_store();
    request(&mut db, &graph, &workflow::START, |host| {
        serve::start(host, "proj".to_owned(), graph.name.clone(), encoded)
    })
    .expect("the gateway takes the start input");
    let stored = logged(&db)
        .into_iter()
        .filter(|(kind, _)| kind == BLOCK_STARTED_STORED)
        .count();
    assert_eq!(stored, LIST_ITEMS_MAX, "every announce is stored");
}

#[test]
fn a_start_input_over_the_state_bound_is_refused() {
    let graph = note_graph();
    assert_eq!(validate(&graph), Ok(()));
    let at_bound = note_delta(STATE_BYTES_MAX - DELTA_TEXT_HEADER);
    assert_eq!(encode_delta(&at_bound).len(), STATE_BYTES_MAX);
    let over = note_delta(STATE_BYTES_MAX - DELTA_TEXT_HEADER + 1);
    assert_eq!(encode_delta(&over).len(), STATE_BYTES_MAX + 1);
    let head = start(&graph, HASH, "proj".into(), &at_bound)
        .expect("a start input at the state bound starts the run")
        .0
        .expect("the run waits on its one block");
    assert_eq!(head.live, Some(WRITE));
    assert_eq!(
        start(&graph, HASH, "proj".into(), &over).err(),
        Some("workflow_delta_too_large")
    );
    let (_temp, mut db) = gateway_store();
    let run = request(&mut db, &graph, &workflow::START, |host| {
        serve::start(
            host,
            "proj".to_owned(),
            graph.name.clone(),
            encode_delta(&at_bound),
        )
    })
    .expect("the gateway takes a start input at the state bound");
    assert_eq!(run, 1);
    let step = request(&mut db, &graph, &workflow::STATUS, |host| {
        serve::status(host, run)
    })
    .expect("the run's status reads")
    .step;
    let answer = request(&mut db, &graph, &workflow::BLOCK_DONE, |host| {
        serve::block_done(
            host,
            run,
            step,
            "write".to_owned(),
            None,
            SteppedOutcome::Done,
            nothing(),
            Caller::Plugin,
        )
    })
    .expect("a run started at the state bound steps on");
    assert_eq!(answer, BlockDone::Accepted);
    assert_eq!(
        request(&mut db, &graph, &workflow::START, |host| {
            serve::start(
                host,
                "proj".to_owned(),
                graph.name.clone(),
                encode_delta(&over),
            )
        })
        .err(),
        Some(rejected("workflow_codec_bounds"))
    );
}
