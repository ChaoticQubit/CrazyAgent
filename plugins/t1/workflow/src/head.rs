use crate::codec::{Reader, decode_state, put_len, put_state, put_text, state_len};
use crate::graph::Graph;
use crate::state::State;
use crate::{HEAD_HEADER_BYTES_MAX, LIST_ITEMS_MAX, SUB_DEPTH_MAX, VALUE_BYTES_MAX};
use alloc::string::String;
use alloc::vec::Vec;

/// The most bytes of the project id a head names.
pub const PROJECT_BYTES_MAX: usize = 128;

/// The most bytes of the workflow name a head names, so the asker name
/// `engine:workflow:<run>.<workflow>` stays within its bound.
pub const HEAD_WORKFLOW_BYTES_MAX: usize = 43;

/// The most bytes of the reason a paused run gives.
pub const PAUSED_BYTES_MAX: usize = 64;

/// The most bytes of the emits a run owes and has not sent.
pub const UNSENT_BYTES_MAX: usize = 8_192;

/// The most items one fan-out join waits on, one bit each in `done`.
pub const JOIN_ITEMS_MAX: u8 = 64;

/// The most bytes of a head's header: everything but the unsent bytes and the state.
const HEADER_LEN_MAX: usize = (4 + PROJECT_BYTES_MAX)
    + (4 + HEAD_WORKFLOW_BYTES_MAX)
    + 32
    + 4
    + (1 + 1)
    + (1 + 1 + 1 + 8)
    + (1 + 8 + 1)
    + 1
    + (1 + 4 + PAUSED_BYTES_MAX);

const _: () = assert!(HEADER_LEN_MAX <= HEAD_HEADER_BYTES_MAX);
const _: () = assert!(JOIN_ITEMS_MAX as usize == LIST_ITEMS_MAX);
const _: () = assert!(JOIN_ITEMS_MAX as u32 <= u64::BITS);

/// A run's head record: where it is, what it waits on and its state, one kernel storage
/// value per run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub project: String,
    pub workflow: String,
    pub graph_hash: [u8; 32],
    pub step: u32,
    pub live: Option<u8>,
    pub join: Option<Join>,
    pub parent: Option<(u64, u8)>,
    pub depth: u8,
    pub paused: Option<String>,
    pub unsent: Vec<u8>,
    pub state: State,
}

/// A fan-out join: the fan-out block, how many items it started and one done bit per item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Join {
    pub block: u8,
    pub items: u8,
    pub done: u64,
}

/// The encoded size of a head, counted without encoding it. Input: the head. Output: the
/// byte count `encode_head` writes.
pub fn head_len(head: &Head) -> usize {
    header_len(head) + 4 + head.unsent.len() + state_len(&head.state)
}

/// Encodes a head: the header, the unsent bytes with their length, then the state.
/// Input: the head. Output: the bytes, exactly [`head_len`] long, or `workflow_head_bounds`
/// for a part past its bound or `workflow_state_too_large` when the whole passes
/// [`VALUE_BYTES_MAX`].
pub fn encode_head(head: &Head) -> Result<Vec<u8>, &'static str> {
    if !parts_fit(head) {
        return Err("workflow_head_bounds");
    }
    let length = head_len(head);
    if length > VALUE_BYTES_MAX {
        return Err("workflow_state_too_large");
    }
    let mut out = Vec::with_capacity(length);
    put_text(&mut out, &head.project);
    put_text(&mut out, &head.workflow);
    out.extend_from_slice(&head.graph_hash);
    out.extend_from_slice(&head.step.to_le_bytes());
    match head.live {
        None => out.push(0),
        Some(block) => out.extend_from_slice(&[1, block]),
    }
    match head.join {
        None => out.push(0),
        Some(join) => {
            out.extend_from_slice(&[1, join.block, join.items]);
            out.extend_from_slice(&join.done.to_le_bytes());
        }
    }
    match head.parent {
        None => out.push(0),
        Some((run, block)) => {
            out.push(1);
            out.extend_from_slice(&run.to_le_bytes());
            out.push(block);
        }
    }
    out.push(head.depth);
    match &head.paused {
        None => out.push(0),
        Some(reason) => {
            out.push(1);
            put_text(&mut out, reason);
        }
    }
    assert!(out.len() <= HEADER_LEN_MAX);
    put_len(&mut out, head.unsent.len());
    out.extend_from_slice(&head.unsent);
    put_state(&mut out, &head.state);
    assert_eq!(out.len(), length);
    Ok(out)
}

/// Decodes a head of a graph, refusing every bound before it allocates past it. Inputs:
/// the graph the run follows and the bytes. Output: the head, or `workflow_codec_bounds`
/// for a part past its bound or a block off the graph, `workflow_codec_tag`,
/// `workflow_codec_cut`, `workflow_codec_trailing` or another codec refusal.
pub fn decode_head(graph: &Graph, bytes: &[u8]) -> Result<Head, &'static str> {
    if bytes.len() > VALUE_BYTES_MAX {
        return Err("workflow_codec_bounds");
    }
    let mut reader = Reader::new(bytes);
    let project = reader.text(PROJECT_BYTES_MAX)?;
    let workflow = reader.text(HEAD_WORKFLOW_BYTES_MAX)?;
    let graph_hash = reader.array::<32>()?;
    let step = u32::from_le_bytes(reader.array()?);
    let on_graph = |block: u8| {
        if usize::from(block) < graph.blocks.len() {
            Ok(block)
        } else {
            Err("workflow_codec_bounds")
        }
    };
    let live = match reader.u8()? {
        0 => None,
        1 => Some(on_graph(reader.u8()?)?),
        _ => return Err("workflow_codec_tag"),
    };
    let join = match reader.u8()? {
        0 => None,
        1 => {
            let join = Join {
                block: on_graph(reader.u8()?)?,
                items: reader.u8()?,
                done: u64::from_le_bytes(reader.array()?),
            };
            if !join_fits(join) {
                return Err("workflow_codec_bounds");
            }
            Some(join)
        }
        _ => return Err("workflow_codec_tag"),
    };
    let parent = match reader.u8()? {
        0 => None,
        1 => Some((u64::from_le_bytes(reader.array()?), reader.u8()?)),
        _ => return Err("workflow_codec_tag"),
    };
    let depth = reader.u8()?;
    if depth > SUB_DEPTH_MAX {
        return Err("workflow_codec_bounds");
    }
    let paused = match reader.u8()? {
        0 => None,
        1 => Some(reader.text(PAUSED_BYTES_MAX)?),
        _ => return Err("workflow_codec_tag"),
    };
    let unsent_len = reader.length(UNSENT_BYTES_MAX)?;
    let unsent = Vec::from(reader.take(unsent_len)?);
    let state = decode_state(graph, reader.rest())?;
    let head = Head {
        project,
        workflow,
        graph_hash,
        step,
        live,
        join,
        parent,
        depth,
        paused,
        unsent,
        state,
    };
    assert!(parts_fit(&head));
    assert_eq!(head_len(&head), bytes.len());
    Ok(head)
}

/// The encoded size of a head's header. Input: the head. Output: the byte count.
fn header_len(head: &Head) -> usize {
    (4 + head.project.len())
        + (4 + head.workflow.len())
        + 32
        + 4
        + 1
        + usize::from(head.live.is_some())
        + 1
        + if head.join.is_some() { 1 + 1 + 8 } else { 0 }
        + 1
        + if head.parent.is_some() { 8 + 1 } else { 0 }
        + 1
        + 1
        + head.paused.as_ref().map_or(0, |reason| 4 + reason.len())
}

/// Whether every part of a head is within its own bound. Input: the head. Output: true
/// when it fits.
fn parts_fit(head: &Head) -> bool {
    head.project.len() <= PROJECT_BYTES_MAX
        && head.workflow.len() <= HEAD_WORKFLOW_BYTES_MAX
        && head.depth <= SUB_DEPTH_MAX
        && head
            .paused
            .as_ref()
            .is_none_or(|reason| reason.len() <= PAUSED_BYTES_MAX)
        && head.unsent.len() <= UNSENT_BYTES_MAX
        && head.join.is_none_or(join_fits)
}

/// Whether a join waits on at most [`JOIN_ITEMS_MAX`] items and marks done only items it
/// started. Input: the join. Output: true when it fits.
fn join_fits(join: Join) -> bool {
    join.items <= JOIN_ITEMS_MAX
        && join
            .done
            .checked_shr(u32::from(join.items))
            .is_none_or(|beyond| beyond == 0)
}
