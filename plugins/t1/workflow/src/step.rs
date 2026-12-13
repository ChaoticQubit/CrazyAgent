use crate::graph::{Graph, When, is_fan_out_child};
use crate::state::{State, Value};
use crate::{END, START};

/// Where a run goes after a block finishes: the next block, the end, its step cap, or
/// nowhere because no edge's condition holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Block(u8),
    End,
    StepLimit,
    NoEdge,
}

/// A run's step count, one per finished block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub step: u32,
}

/// Picks where a run goes: from [`START`] the first start edge whose condition holds,
/// counting no step; after a finished block one more step, then the first edge out of it,
/// in file order, whose condition holds. Inputs: the validated graph, the run, its state
/// and START or the finished block, never a fan-out child. Output: the next block, End,
/// StepLimit once the count passes the graph's cap, or NoEdge.
pub fn step(graph: &Graph, run: &mut Run, state: &State, done: u8) -> Next {
    assert!(
        done == START || usize::from(done) < graph.blocks.len(),
        "the run enters at START or a block of the graph finished"
    );
    assert!(
        !is_fan_out_child(graph, done),
        "the runtime steps a fan-out child's parent, never the child"
    );
    assert_eq!(state.values.len(), graph.fields.len());
    if done != START {
        run.step = run.step.saturating_add(1);
        if run.step > u32::from(graph.steps) {
            return Next::StepLimit;
        }
    }
    let taken = graph
        .edges
        .iter()
        .find(|edge| edge.from == done && holds(&edge.when, state));
    match taken {
        Some(edge) if edge.to == END => Next::End,
        Some(edge) => Next::Block(edge.to),
        None => Next::NoEdge,
    }
}

/// Whether a condition holds on a state. Inputs: a validated condition and the state.
/// Output: true when it holds.
fn holds(when: &When, state: &State) -> bool {
    let value = |at: u8| state.values.get(usize::from(at)).and_then(Option::as_ref);
    let number = |at: u8| match value(at) {
        Some(Value::U64(n)) => *n,
        _ => 0,
    };
    let filled = |at: u8| match value(at) {
        Some(Value::Text(text)) => !text.is_empty(),
        Some(Value::List(items)) => !items.is_empty(),
        _ => false,
    };
    match when {
        When::Always => true,
        When::IsTrue(at) => matches!(value(*at), Some(Value::Bool(true))),
        When::IsFalse(at) => !matches!(value(*at), Some(Value::Bool(true))),
        When::NonEmpty(at) => filled(*at),
        When::Empty(at) => !filled(*at),
        When::Lt(at, bound) => number(*at) < *bound,
        When::Ge(at, bound) => number(*at) >= *bound,
        When::And(terms) => terms.iter().all(|term| holds(term, state)),
    }
}
