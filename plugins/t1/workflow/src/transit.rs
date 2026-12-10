use crate::codec::{Reader, decode_delta, encode_delta, put_text};
use crate::graph::{BlockKind, Graph, is_fan_out_child};
use crate::head::{HEAD_WORKFLOW_BYTES_MAX, Head, Join, PROJECT_BYTES_MAX};
use crate::state::{Delta, State, Value, answer_delta, merge, merge_within};
use crate::step::{Next, Run, step};
use crate::{DELTA_BYTES_MAX, LIST_ITEMS_MAX, START, STATE_BYTES_MAX};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// The most events one transition returns: a checkpoint and one announce per fan-out item,
/// or the run start and those announces.
pub const EVENTS_MAX: usize = 66;

/// The most bytes of one fan-out item's text, copied into its announce.
pub const FAN_OUT_ITEM_BYTES_MAX: usize = 200;

/// The most events the engine's batched emit takes in one call.
const EMIT_BATCH_EVENTS_MAX: usize = 128;

const _: () = assert!(LIST_ITEMS_MAX + 2 <= EVENTS_MAX);
const _: () = assert!(EVENTS_MAX <= EMIT_BATCH_EVENTS_MAX);

/// The refusal for a finish that names a block of the graph the run does not wait on now,
/// as an older announce can.
pub const NOT_LIVE: &str = "workflow_block_not_live";

/// The refusal for a finish no announce can name: no block of the graph, a fan-out block
/// itself, a child without its item or a block that is not a child with one.
pub const UNKNOWN: &str = "workflow_block_unknown";

/// What a transition tells the world, in order, for the caller to emit in one batch. A
/// fan-out item's announce carries its index and text; a finished child's checkpoint
/// carries its index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    RunStarted {
        workflow: String,
    },
    BlockStarted {
        step: u32,
        block: u8,
        kind: &'static str,
        index: Option<u8>,
        item: Option<String>,
    },
    Stepped {
        step: u32,
        block: u8,
        outcome: Outcome,
        item: Option<u8>,
        delta: Vec<u8>,
    },
    RunEnded {
        reason: &'static str,
    },
}

/// How a block ended: done with its output, failed, or refused by what it called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Failed,
    Refused,
}

/// Who finishes a block: the engine itself, or a plugin through the served call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    Engine,
    Plugin,
}

/// The owner's answer to an owner question block: the option picked and a comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub pick: u16,
    pub comment: Option<String>,
}

/// Encodes an answer: the pick, then 0 or 1 and the comment with its length. Input: the
/// answer. Output: the bytes.
pub fn encode_answer(answer: &Answer) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&answer.pick.to_le_bytes());
    match &answer.comment {
        None => out.push(0),
        Some(comment) => {
            out.push(1);
            put_text(&mut out, comment);
        }
    }
    out
}

/// Decodes an answer, its comment bounded by the delta bound. Input: the bytes. Output:
/// the answer, or `workflow_codec_cut`, `workflow_codec_tag`, `workflow_codec_bounds`,
/// `workflow_codec_text` or `workflow_codec_trailing`.
pub fn decode_answer(bytes: &[u8]) -> Result<Answer, &'static str> {
    let mut reader = Reader::new(bytes);
    let pick = u16::from_le_bytes(reader.array()?);
    let comment = match reader.u8()? {
        0 => None,
        1 => Some(reader.text(DELTA_BYTES_MAX)?),
        _ => return Err("workflow_codec_tag"),
    };
    reader.finish()?;
    Ok(Answer { pick, comment })
}

/// Starts a run: merges the input into an empty state and announces the first block the
/// start edges reach. No event carries the input, so it is bounded by the run state, not by
/// the checkpoint delta. Inputs: the validated graph, its hash, the project and the input.
/// Output: the head, none when the start edges ended the run at once, and the events, or
/// `workflow_head_bounds`, a merge refusal or `workflow_item_too_large`.
pub fn start(
    graph: &Graph,
    hash: [u8; 32],
    project: String,
    input: &Delta,
) -> Result<(Option<Head>, Vec<Event>), &'static str> {
    if project.len() > PROJECT_BYTES_MAX || graph.name.len() > HEAD_WORKFLOW_BYTES_MAX {
        return Err("workflow_head_bounds");
    }
    let mut state = State {
        values: vec![None; graph.fields.len()],
    };
    merge_within(graph, &mut state, input, STATE_BYTES_MAX)?;
    let mut head = Head {
        project,
        workflow: graph.name.clone(),
        graph_hash: hash,
        step: 0,
        live: None,
        join: None,
        parent: None,
        depth: 0,
        paused: None,
        gaps: 0,
        pending: None,
        state,
    };
    let mut events = vec![Event::RunStarted {
        workflow: graph.name.clone(),
    }];
    let ended = advance(graph, &mut head, START, None, &mut events)?;
    assert!(events.len() <= EVENTS_MAX);
    Ok((if ended { None } else { Some(head) }, events))
}

/// Finishes a block of a run: refuses a block no announce names, a step other than the one
/// the run stands at, a block the run does not wait on, an owner question finished by a
/// plugin and a paused run before anything steps; then merges the output, and steps on
/// unless a fan-out still waits on other items. Inputs: the validated graph, the head, the
/// step the finished block was announced at, the block, the fan-out item, the outcome, the
/// encoded output (an answer for an owner question, else a delta) and the caller.
/// Output: the new head, none when the run ended, and the events, or
/// `workflow_block_unknown`, `workflow_block_not_live`, `workflow_ask_owner_caller`,
/// `workflow_run_paused`, a codec, answer or merge refusal, or `workflow_item_too_large`.
#[allow(clippy::too_many_arguments)]
pub fn finish(
    graph: &Graph,
    head: &Head,
    step: u32,
    block: u8,
    item: Option<u8>,
    outcome: Outcome,
    output: &[u8],
    caller: Caller,
) -> Result<(Option<Head>, Vec<Event>), &'static str> {
    let Some(finished) = graph.blocks.get(usize::from(block)) else {
        return Err(UNKNOWN);
    };
    let fan_out = matches!(finished.kind, BlockKind::FanOut { .. });
    if fan_out || is_fan_out_child(graph, block) != item.is_some() {
        return Err(UNKNOWN);
    }
    if step != head.step {
        return Err(NOT_LIVE);
    }
    let joined = joined_item(graph, head, block, item);
    let alone = item.is_none() && head.join.is_none() && head.live == Some(block);
    if joined.is_none() && !alone {
        return Err(NOT_LIVE);
    }
    let asks = matches!(finished.kind, BlockKind::AskOwner { .. });
    if asks && caller == Caller::Plugin {
        return Err("workflow_ask_owner_caller");
    }
    if head.paused.is_some() {
        return Err("workflow_run_paused");
    }
    let delta = match outcome {
        Outcome::Done if asks => {
            let answer = decode_answer(output)?;
            answer_delta(graph, block, answer.pick, answer.comment)?
        }
        Outcome::Done => decode_delta(graph, output)?,
        Outcome::Failed | Outcome::Refused => Delta { sets: Vec::new() },
    };
    let mut next = head.clone();
    merge(graph, &mut next.state, &delta)?;
    let stepped = Event::Stepped {
        step: next.step,
        block,
        outcome,
        item: joined,
        delta: encode_delta(&delta),
    };
    let mut events = Vec::new();
    let ended = match joined {
        Some(at) => {
            let mut join = next.join.expect("a joined item has a join");
            join.done |= 1 << at;
            assert!(join.done & !all_items(join.items) == 0);
            events.push(stepped);
            if join.done != all_items(join.items) {
                next.join = Some(join);
                return Ok((Some(next), events));
            }
            next.join = None;
            advance(graph, &mut next, join.block, None, &mut events)?
        }
        None => advance(graph, &mut next, block, Some(stepped), &mut events)?,
    };
    assert!(events.len() <= EVENTS_MAX);
    Ok((if ended { None } else { Some(next) }, events))
}

/// The item a finish names when it finishes an unset item of the live fan-out's child.
/// Inputs: the graph, the head, the block and the item. Output: the item, or none.
fn joined_item(graph: &Graph, head: &Head, block: u8, item: Option<u8>) -> Option<u8> {
    let (Some(live), Some(join), Some(item)) = (head.live, head.join, item) else {
        return None;
    };
    let child = match graph.blocks.get(usize::from(live))?.kind {
        BlockKind::FanOut { block: child, .. } => child,
        _ => return None,
    };
    let bit = 1_u64.checked_shl(u32::from(item))?;
    let unset = item < join.items && join.done & bit == 0;
    (live == join.block && child == block && unset).then_some(item)
}

/// The done bits of a join whose every item finished. Input: the item count, at most 64.
/// Output: the mask.
fn all_items(items: u8) -> u64 {
    assert!(u32::from(items) <= u64::BITS);
    u64::MAX
        .checked_shr(u64::BITS - u32::from(items))
        .unwrap_or(0)
}

/// Steps a run on from START or a finished block until it waits on a block or ends: an
/// empty fan-out steps on at once, a fan-out with items announces one block per item.
/// Inputs: the graph, the head to change, where to step from, the checkpoint to emit once
/// the step is counted (its step set to the counted one), and the events to extend.
/// Output: true when the run ended, or `workflow_item_too_large`.
fn advance(
    graph: &Graph,
    head: &mut Head,
    from: u8,
    mut stepped: Option<Event>,
    events: &mut Vec<Event>,
) -> Result<bool, &'static str> {
    let mut run = Run { step: head.step };
    let mut done = from;
    loop {
        let next = step(graph, &mut run, &head.state, done);
        head.step = run.step;
        if let Some(mut checkpoint) = stepped.take() {
            if let Event::Stepped { step, .. } = &mut checkpoint {
                *step = head.step;
            }
            events.push(checkpoint);
        }
        let block = match next {
            Next::Block(block) => block,
            Next::End => return Ok(ended(head, events, "end")),
            Next::StepLimit => return Ok(ended(head, events, "workflow_step_limit")),
            Next::NoEdge => return Ok(ended(head, events, "workflow_no_edge")),
        };
        let kind = &graph.blocks[usize::from(block)].kind;
        let BlockKind::FanOut { over, block: child } = *kind else {
            head.live = Some(block);
            head.join = None;
            events.push(Event::BlockStarted {
                step: head.step,
                block,
                kind: kind_name(kind),
                index: None,
                item: None,
            });
            return Ok(false);
        };
        let items = match &head.state.values[usize::from(over)] {
            Some(Value::List(items)) => items.as_slice(),
            _ => &[],
        };
        if items.is_empty() {
            done = block;
            continue;
        }
        if items.iter().any(|item| item.len() > FAN_OUT_ITEM_BYTES_MAX) {
            return Err("workflow_item_too_large");
        }
        let count = u8::try_from(items.len()).expect("a list holds at most 64 items");
        let child_kind = kind_name(&graph.blocks[usize::from(child)].kind);
        for (index, item) in (0..count).zip(items) {
            events.push(Event::BlockStarted {
                step: head.step,
                block: child,
                kind: child_kind,
                index: Some(index),
                item: Some(item.clone()),
            });
        }
        head.live = Some(block);
        head.join = Some(Join {
            block,
            items: count,
            done: 0,
        });
        return Ok(false);
    }
}

/// Rebuilds the announces a head owes from the head alone: its live block, or each unset
/// item of its live fan-out with the item's text read from the list the fan-out runs over.
/// Inputs: the graph and a head decoded against it. Output: the announces, none for an
/// ended head, or `workflow_codec_bounds` for a join on a block that is not a fan-out.
pub fn announces(graph: &Graph, head: &Head) -> Result<Vec<Event>, &'static str> {
    let Some(live) = head.live else {
        return Ok(Vec::new());
    };
    let kind = &graph.blocks[usize::from(live)].kind;
    let Some(join) = head.join else {
        return Ok(vec![Event::BlockStarted {
            step: head.step,
            block: live,
            kind: kind_name(kind),
            index: None,
            item: None,
        }]);
    };
    let BlockKind::FanOut { over, block: child } = *kind else {
        return Err("workflow_codec_bounds");
    };
    let items = match &head.state.values[usize::from(over)] {
        Some(Value::List(items)) => items.as_slice(),
        _ => &[],
    };
    let child_kind = kind_name(&graph.blocks[usize::from(child)].kind);
    let mut events = Vec::new();
    for index in 0..join.items {
        if join.done & (1_u64 << index) != 0 {
            continue;
        }
        events.push(Event::BlockStarted {
            step: head.step,
            block: child,
            kind: child_kind,
            index: Some(index),
            item: items.get(usize::from(index)).cloned(),
        });
    }
    assert!(events.len() <= usize::from(join.items));
    Ok(events)
}

/// Ends a run: clears what it waits on and emits its end. Inputs: the head, the events and
/// the reason. Output: true.
fn ended(head: &mut Head, events: &mut Vec<Event>, reason: &'static str) -> bool {
    head.live = None;
    head.join = None;
    events.push(Event::RunEnded { reason });
    true
}

/// The name an announce gives a block kind. Input: the kind. Output: the name.
fn kind_name(kind: &BlockKind) -> &'static str {
    match kind {
        BlockKind::Agent { .. } => "agent",
        BlockKind::Tool { .. } => "tool",
        BlockKind::Check { .. } => "check",
        BlockKind::AskOwner { .. } => "ask_owner",
        BlockKind::FanOut { .. } => "fan_out",
        BlockKind::Landing { .. } => "landing",
        BlockKind::Sub { .. } => "sub",
    }
}
