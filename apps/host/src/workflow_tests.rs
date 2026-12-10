use crazyagent_plugin_workflow::{
    Block, BlockKind, Caller, Delta, END, Edge, Event, FieldSpec, Graph, Head, Kind, Merge,
    NOT_LIVE, Outcome, START, STEPS_DEFAULT, Value, When, encode_delta, finish, start,
};

/// The field the check block writes and the loop edge reads.
const PASSED: u8 = 0;
/// The field counting attempts, so the loop edge stops after three.
const ATTEMPTS: u8 = 1;
/// The block the run announces twice, once before and once after the check.
const IMPLEMENT: u8 = 0;
/// The check block the run waits on between the two implement announces.
const CHECK: u8 = 1;
/// The graph hash every row's head carries.
const HASH: [u8; 32] = [9; 32];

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
