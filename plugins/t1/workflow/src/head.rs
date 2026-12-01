use crate::codec::{Reader, decode_state, put_state, put_text, state_len};
use crate::graph::Graph;
use crate::state::State;
use crate::{
    HEAD_HEADER_BYTES_MAX, LIST_ITEMS_MAX, STATE_BYTES_MAX, SUB_DEPTH_MAX, VALUE_BYTES_MAX,
};
use alloc::string::String;
use alloc::vec::Vec;

/// The most bytes of the project id a head names.
pub const PROJECT_BYTES_MAX: usize = 128;

/// The most bytes of the workflow name a head names, so the asker name
/// `engine:workflow:<run>.<workflow>` stays within its bound.
pub const HEAD_WORKFLOW_BYTES_MAX: usize = 43;

/// The most bytes of the reason a paused run gives.
pub const PAUSED_BYTES_MAX: usize = 64;

/// The most items one fan-out join waits on, one bit each in `done`.
pub const JOIN_ITEMS_MAX: u8 = 64;

/// The most bytes of a head's header: everything but the state.
const HEADER_LEN_MAX: usize = (4 + PROJECT_BYTES_MAX)
    + (4 + HEAD_WORKFLOW_BYTES_MAX)
    + 32
    + 4
    + (1 + 1)
    + (1 + 1 + 1 + 8)
    + (1 + 8 + 1)
    + 1
    + (1 + 4 + PAUSED_BYTES_MAX)
    + 4
    + 1;

const _: () = assert!(HEADER_LEN_MAX <= HEAD_HEADER_BYTES_MAX);
const _: () = assert!(HEAD_HEADER_BYTES_MAX + STATE_BYTES_MAX <= VALUE_BYTES_MAX);
const _: () = assert!(JOIN_ITEMS_MAX as usize == LIST_ITEMS_MAX);
const _: () = assert!(JOIN_ITEMS_MAX as u32 <= u64::BITS);

/// What a run owes the log after the emit budget refused its events: the announces of
/// what it waits on, or its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    Announce,
    End(EndReason),
}

/// Why a run ended, kept in a head whose end the emit budget delayed so the resent end
/// names the same reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    End,
    StepLimit,
    NoEdge,
}

impl EndReason {
    /// The reason as `WorkflowRunEnded` carries it. Output: the code.
    pub fn code(self) -> &'static str {
        match self {
            EndReason::End => "end",
            EndReason::StepLimit => "workflow_step_limit",
            EndReason::NoEdge => "workflow_no_edge",
        }
    }

    /// The reason a code names. Input: the code. Output: the reason, or none for a code
    /// no run ends with.
    pub fn of_code(code: &str) -> Option<EndReason> {
        [EndReason::End, EndReason::StepLimit, EndReason::NoEdge]
            .into_iter()
            .find(|reason| reason.code() == code)
    }
}

/// A run's head record: where it is, what it waits on, the checkpoints the emit budget
/// dropped, what it still owes the log and its state, one kernel storage value per run.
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
    pub gaps: u32,
    pub pending: Option<Pending>,
    pub state: State,
}

/// A fan-out join: the fan-out block, how many items it started and one done bit per item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Join {
    pub block: u8,
    pub items: u8,
    pub done: u64,
}

/// Every part of a head but its state, as encoded ahead of it.
struct Header {
    project: String,
    workflow: String,
    graph_hash: [u8; 32],
    step: u32,
    live: Option<u8>,
    join: Option<Join>,
    parent: Option<(u64, u8)>,
    depth: u8,
    paused: Option<String>,
    gaps: u32,
    pending: Option<Pending>,
}

/// The header of a head. Input: the head. Output: a copy of every part but the state.
fn header_of(head: &Head) -> Header {
    Header {
        project: head.project.clone(),
        workflow: head.workflow.clone(),
        graph_hash: head.graph_hash,
        step: head.step,
        live: head.live,
        join: head.join,
        parent: head.parent,
        depth: head.depth,
        paused: head.paused.clone(),
        gaps: head.gaps,
        pending: head.pending,
    }
}

/// The encoded size of a head, counted without encoding it. Input: the head. Output: the
/// byte count `encode_head` writes.
pub fn head_len(head: &Head) -> usize {
    header_len(&header_of(head)) + state_len(&head.state)
}

/// Encodes a head: the header, then the state. Input: the head. Output: the bytes, exactly
/// [`head_len`] long, or `workflow_head_bounds` for a header part past its bound or
/// `workflow_state_too_large` for a state past [`STATE_BYTES_MAX`].
pub fn encode_head(head: &Head) -> Result<Vec<u8>, &'static str> {
    let header = header_of(head);
    if !header_fits(&header) {
        return Err("workflow_head_bounds");
    }
    if state_len(&head.state) > STATE_BYTES_MAX {
        return Err("workflow_state_too_large");
    }
    let length = head_len(head);
    assert!(length <= VALUE_BYTES_MAX);
    let mut out = Vec::with_capacity(length);
    put_header(&mut out, &header);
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
    let header = read_header(&mut reader)?;
    let on_graph = |block: u8| usize::from(block) < graph.blocks.len();
    if !header.live.is_none_or(on_graph) || !header.join.is_none_or(|join| on_graph(join.block)) {
        return Err("workflow_codec_bounds");
    }
    let state = decode_state(graph, reader.rest())?;
    let head = Head {
        project: header.project,
        workflow: header.workflow,
        graph_hash: header.graph_hash,
        step: header.step,
        live: header.live,
        join: header.join,
        parent: header.parent,
        depth: header.depth,
        paused: header.paused,
        gaps: header.gaps,
        pending: header.pending,
        state,
    };
    assert!(header_fits(&header_of(&head)));
    assert_eq!(head_len(&head), bytes.len());
    Ok(head)
}

/// What a head says about itself without its graph: its project, the workflow it follows,
/// the hash of the graph it was started on, its step count, its dropped checkpoints, why
/// it is paused and what it still owes the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub project: String,
    pub workflow: String,
    pub graph_hash: [u8; 32],
    pub step: u32,
    pub gaps: u32,
    pub paused: Option<String>,
    pub pending: Option<Pending>,
}

/// Reads a head's identity from its header alone, without its graph. Input: the head's
/// bytes. Output: the identity, or a codec refusal.
pub fn head_identity(bytes: &[u8]) -> Result<Identity, &'static str> {
    if bytes.len() > VALUE_BYTES_MAX {
        return Err("workflow_codec_bounds");
    }
    let header = read_header(&mut Reader::new(bytes))?;
    Ok(Identity {
        project: header.project,
        workflow: header.workflow,
        graph_hash: header.graph_hash,
        step: header.step,
        gaps: header.gaps,
        paused: header.paused,
        pending: header.pending,
    })
}

/// Pauses an encoded head without its graph, for a run whose graph changed: the header is
/// read and written again with the reason, and the state bytes are kept as they are.
/// Inputs: the head's bytes and the reason. Output: the new bytes, or
/// `workflow_head_bounds` for a reason past [`PAUSED_BYTES_MAX`], `workflow_codec_bounds`
/// for a state past its bound, or a codec refusal.
pub fn pause_encoded(bytes: &[u8], reason: &str) -> Result<Vec<u8>, &'static str> {
    if reason.len() > PAUSED_BYTES_MAX {
        return Err("workflow_head_bounds");
    }
    if bytes.len() > VALUE_BYTES_MAX {
        return Err("workflow_codec_bounds");
    }
    let mut reader = Reader::new(bytes);
    let mut header = read_header(&mut reader)?;
    let state = reader.rest();
    if state.len() > STATE_BYTES_MAX {
        return Err("workflow_codec_bounds");
    }
    header.paused = Some(String::from(reason));
    assert!(header_fits(&header));
    let mut out = Vec::with_capacity(header_len(&header) + state.len());
    put_header(&mut out, &header);
    out.extend_from_slice(state);
    assert!(out.len() <= VALUE_BYTES_MAX);
    Ok(out)
}

/// Writes a header. Inputs: the bytes to extend and the header, within its bounds.
/// Output: none; the bytes grow by [`header_len`].
fn put_header(out: &mut Vec<u8>, header: &Header) {
    let before = out.len();
    put_text(out, &header.project);
    put_text(out, &header.workflow);
    out.extend_from_slice(&header.graph_hash);
    out.extend_from_slice(&header.step.to_le_bytes());
    match header.live {
        None => out.push(0),
        Some(block) => out.extend_from_slice(&[1, block]),
    }
    match header.join {
        None => out.push(0),
        Some(join) => {
            out.extend_from_slice(&[1, join.block, join.items]);
            out.extend_from_slice(&join.done.to_le_bytes());
        }
    }
    match header.parent {
        None => out.push(0),
        Some((run, block)) => {
            out.push(1);
            out.extend_from_slice(&run.to_le_bytes());
            out.push(block);
        }
    }
    out.push(header.depth);
    match &header.paused {
        None => out.push(0),
        Some(reason) => {
            out.push(1);
            put_text(out, reason);
        }
    }
    out.extend_from_slice(&header.gaps.to_le_bytes());
    out.push(match header.pending {
        None => 0,
        Some(Pending::Announce) => 1,
        Some(Pending::End(EndReason::End)) => 2,
        Some(Pending::End(EndReason::StepLimit)) => 3,
        Some(Pending::End(EndReason::NoEdge)) => 4,
    });
    assert_eq!(out.len() - before, header_len(header));
    assert!(out.len() - before <= HEADER_LEN_MAX);
}

/// Reads a header, refusing every bound before it allocates past it. Input: the reader at
/// the head's start. Output: the header, or `workflow_codec_bounds`, `workflow_codec_tag`,
/// `workflow_codec_cut` or another codec refusal.
fn read_header(reader: &mut Reader<'_>) -> Result<Header, &'static str> {
    let project = reader.text(PROJECT_BYTES_MAX)?;
    let workflow = reader.text(HEAD_WORKFLOW_BYTES_MAX)?;
    let graph_hash = reader.array::<32>()?;
    let step = u32::from_le_bytes(reader.array()?);
    let live = match reader.u8()? {
        0 => None,
        1 => Some(reader.u8()?),
        _ => return Err("workflow_codec_tag"),
    };
    let join = match reader.u8()? {
        0 => None,
        1 => {
            let join = Join {
                block: reader.u8()?,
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
    let gaps = u32::from_le_bytes(reader.array()?);
    let pending = match reader.u8()? {
        0 => None,
        1 => Some(Pending::Announce),
        2 => Some(Pending::End(EndReason::End)),
        3 => Some(Pending::End(EndReason::StepLimit)),
        4 => Some(Pending::End(EndReason::NoEdge)),
        _ => return Err("workflow_codec_tag"),
    };
    Ok(Header {
        project,
        workflow,
        graph_hash,
        step,
        live,
        join,
        parent,
        depth,
        paused,
        gaps,
        pending,
    })
}

/// The encoded size of a header. Input: the header. Output: the byte count.
fn header_len(header: &Header) -> usize {
    (4 + header.project.len())
        + (4 + header.workflow.len())
        + 32
        + 4
        + 1
        + usize::from(header.live.is_some())
        + 1
        + if header.join.is_some() { 1 + 1 + 8 } else { 0 }
        + 1
        + if header.parent.is_some() { 8 + 1 } else { 0 }
        + 1
        + 1
        + header.paused.as_ref().map_or(0, |reason| 4 + reason.len())
        + 4
        + 1
}

/// Whether every part of a header is within its own bound. Input: the header. Output:
/// true when it fits.
fn header_fits(header: &Header) -> bool {
    header.project.len() <= PROJECT_BYTES_MAX
        && header.workflow.len() <= HEAD_WORKFLOW_BYTES_MAX
        && header.depth <= SUB_DEPTH_MAX
        && header
            .paused
            .as_ref()
            .is_none_or(|reason| reason.len() <= PAUSED_BYTES_MAX)
        && header.join.is_none_or(join_fits)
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
