#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod ask;
mod codec;
mod graph;
mod head;
pub mod recovery;
pub mod serve;
mod state;
mod step;
mod transit;
mod work;

pub use crate::codec::{
    decode_delta, decode_graph, decode_state, encode_delta, encode_graph, encode_state,
};
pub use crate::graph::{Block, BlockKind, Edge, FieldSpec, Graph, Kind, Merge, When, validate};
pub use crate::head::{
    EndReason, HEAD_WORKFLOW_BYTES_MAX, Head, Identity, JOIN_ITEMS_MAX, Join, PAUSED_BYTES_MAX,
    PROJECT_BYTES_MAX, Pending, decode_head, encode_head, head_identity, head_len, pause_encoded,
};
pub use crate::serve::WORKFLOW;
pub use crate::state::{Delta, State, Value, answer_delta, merge};
pub use crate::step::{Next, Run, step};
pub use crate::transit::{
    Answer, Caller, EVENTS_MAX, Event, FAN_OUT_ITEM_BYTES_MAX, NOT_LIVE, Outcome, UNKNOWN,
    announces, decode_answer, encode_answer, finish, start,
};
pub use crate::work::{AgentStep, agent_steps, running_runs};
pub use sdk::LIST_ITEMS_MAX;

/// The most bytes one plugin record holds in kernel storage; a run's head record is one.
pub const VALUE_BYTES_MAX: usize = 32_768;
/// The most bytes of a graph, block or field name, and of a block's role, tool, profile,
/// strategy or sub-workflow name.
pub const NAME_BYTES_MAX: usize = 64;
/// The bytes a run's head record keeps for everything but its state.
pub const HEAD_HEADER_BYTES_MAX: usize = 512;
/// The most bytes a run's encoded state may take, so the head record always fits. It also
/// bounds a run's start input, which no event carries.
pub const STATE_BYTES_MAX: usize = VALUE_BYTES_MAX - HEAD_HEADER_BYTES_MAX;
/// The most state fields one graph declares.
pub const FIELDS_MAX: usize = 64;
/// The most blocks one graph holds.
pub const BLOCKS_MAX: usize = 64;
/// The most edges one graph holds.
pub const EDGES_MAX: usize = 128;
/// The deepest a sub-workflow may nest below its top run.
pub const SUB_DEPTH_MAX: u8 = 4;
/// The most bytes one encoded delta a step's checkpoint carries may take, so that event
/// fits its body with the delta written as base64 text. It bounds a block's output and an
/// owner's answer, not a run's start input, which no event carries.
pub const DELTA_BYTES_MAX: usize = 5_376;
/// The bytes a step's checkpoint event body keeps for everything but its delta.
pub const CHECKPOINT_ENVELOPE_BYTES_MAX: usize = 1_024;
/// The step cap a graph gets when its file sets none.
pub const STEPS_DEFAULT: u16 = 200;
/// The highest step cap a graph may set.
pub const STEPS_MAX: u16 = 1_000;
/// The most options of one owner question.
pub const ASK_OPTIONS_MAX: usize = 6;
/// The fewest options of one owner question.
pub const ASK_OPTIONS_MIN: usize = 2;
/// The most bytes of one owner question option.
pub const ASK_OPTION_BYTES_MAX: usize = 200;
/// The most bytes of one owner question's text.
pub const QUESTION_BYTES_MAX: usize = 2_048;
/// The deepest a `when` condition may nest, counting its top level.
pub const WHEN_DEPTH_MAX: usize = 4;
/// The most terms of one `And` condition.
pub const WHEN_TERMS_MAX: usize = 16;
/// The most bytes of one encoded graph.
pub const GRAPH_BYTES_MAX: usize = 65_536;
/// The block index that stands for the start of a run in an edge's source.
pub const START: u8 = u8::MAX - 1;
/// The block index that stands for the end of a run in an edge's target.
pub const END: u8 = u8::MAX;

const _: () = assert!(BLOCKS_MAX < START as usize);
const _: () = assert!(BLOCKS_MAX <= u64::BITS as usize);
const _: () = assert!(STATE_BYTES_MAX + HEAD_HEADER_BYTES_MAX <= VALUE_BYTES_MAX);
const _: () = assert!(
    DELTA_BYTES_MAX.div_ceil(3) * 4 + CHECKPOINT_ENVELOPE_BYTES_MAX <= sdk::EMIT_BODY_BYTES_MAX
);
const _: () = assert!(DELTA_BYTES_MAX < STATE_BYTES_MAX);
const _: () = assert!(ASK_OPTIONS_MIN <= ASK_OPTIONS_MAX);
const _: () = assert!(STEPS_DEFAULT <= STEPS_MAX);
const _: () = assert!(FIELDS_MAX <= u8::MAX as usize);
