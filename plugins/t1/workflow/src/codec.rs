use crate::graph::{Block, BlockKind, Edge, FieldSpec, Graph, Kind, Merge, When, validate};
use crate::state::{Delta, State, Value};
use crate::{
    ASK_OPTION_BYTES_MAX, ASK_OPTIONS_MAX, BLOCKS_MAX, DELTA_BYTES_MAX, EDGES_MAX, FIELDS_MAX,
    GRAPH_BYTES_MAX, LIST_ITEMS_MAX, NAME_BYTES_MAX, QUESTION_BYTES_MAX, STATE_BYTES_MAX,
    WHEN_DEPTH_MAX, WHEN_TERMS_MAX,
};
use alloc::string::String;
use alloc::vec::Vec;

/// Encodes a graph: a u8 tag per enum, a u32 little-endian length before each text and
/// list, little-endian numbers. Input: the graph. Output: the bytes.
pub fn encode_graph(graph: &Graph) -> Vec<u8> {
    let mut out = Vec::new();
    put_text(&mut out, &graph.name);
    out.extend_from_slice(&graph.steps.to_le_bytes());
    put_len(&mut out, graph.fields.len());
    for field in &graph.fields {
        put_text(&mut out, &field.name);
        out.push(kind_tag(field.kind));
        out.push(match field.merge {
            Merge::Replace => 0,
            Merge::Append => 1,
            Merge::Sum => 2,
        });
    }
    put_len(&mut out, graph.blocks.len());
    for block in &graph.blocks {
        put_text(&mut out, &block.name);
        put_block_kind(&mut out, &block.kind);
    }
    put_len(&mut out, graph.edges.len());
    for edge in &graph.edges {
        out.push(edge.from);
        out.push(edge.to);
        put_when(&mut out, &edge.when);
    }
    assert_eq!(out.len(), graph_len(graph));
    assert!(out.len() <= GRAPH_BYTES_MAX);
    out
}

/// Decodes and validates a graph, refusing input past its bounds before it allocates.
/// Input: the bytes. Output: the graph, or `workflow_codec_cut`, `workflow_codec_tag`,
/// `workflow_codec_trailing`, `workflow_codec_bounds`, `workflow_codec_text` or a
/// validation code.
pub fn decode_graph(bytes: &[u8]) -> Result<Graph, &'static str> {
    if bytes.len() > GRAPH_BYTES_MAX {
        return Err("workflow_codec_bounds");
    }
    let mut reader = Reader { bytes, at: 0 };
    let name = reader.text(NAME_BYTES_MAX)?;
    let steps = u16::from_le_bytes(reader.array()?);
    let count = reader.count(FIELDS_MAX)?;
    let mut fields = Vec::with_capacity(count);
    for _ in 0..count {
        let name = reader.text(NAME_BYTES_MAX)?;
        let kind = tag_kind(reader.u8()?)?;
        let merge = match reader.u8()? {
            0 => Merge::Replace,
            1 => Merge::Append,
            2 => Merge::Sum,
            _ => return Err("workflow_codec_tag"),
        };
        fields.push(FieldSpec { name, kind, merge });
    }
    let count = reader.count(BLOCKS_MAX)?;
    let mut blocks = Vec::with_capacity(count);
    for _ in 0..count {
        let name = reader.text(NAME_BYTES_MAX)?;
        let kind = reader.block_kind()?;
        blocks.push(Block { name, kind });
    }
    let count = reader.count(EDGES_MAX)?;
    let mut edges = Vec::with_capacity(count);
    for _ in 0..count {
        let from = reader.u8()?;
        let to = reader.u8()?;
        let when = reader.when(1)?;
        edges.push(Edge { from, to, when });
    }
    reader.finish()?;
    let graph = Graph {
        name,
        steps,
        fields,
        blocks,
        edges,
    };
    validate(&graph)?;
    Ok(graph)
}

/// Encodes a state: the field count, then per field 0 for unset or 1 and the value.
/// Input: the state. Output: the bytes, exactly [`state_len`] long.
pub fn encode_state(state: &State) -> Vec<u8> {
    let mut out = Vec::with_capacity(state_len(state));
    put_state(&mut out, state);
    assert_eq!(out.len(), state_len(state));
    out
}

/// Appends a state's encoding, [`state_len`] bytes. Inputs: the output and the state.
/// Output: none.
pub(crate) fn put_state(out: &mut Vec<u8>, state: &State) {
    put_len(out, state.values.len());
    for slot in &state.values {
        match slot {
            None => out.push(0),
            Some(value) => {
                out.push(1);
                put_value(out, value);
            }
        }
    }
}

/// Decodes a state of a graph: one slot per field, each value of its field's kind.
/// Inputs: the graph and the bytes. Output: the state, or `workflow_codec_bounds` for a
/// size or field count off the graph, `workflow_codec_tag` for a value of another kind, or
/// another codec refusal.
pub fn decode_state(graph: &Graph, bytes: &[u8]) -> Result<State, &'static str> {
    if bytes.len() > STATE_BYTES_MAX {
        return Err("workflow_codec_bounds");
    }
    let mut reader = Reader { bytes, at: 0 };
    let count = reader.count(FIELDS_MAX)?;
    if count != graph.fields.len() {
        return Err("workflow_codec_bounds");
    }
    let mut values = Vec::with_capacity(count);
    for field in &graph.fields {
        let slot = match reader.u8()? {
            0 => None,
            1 => {
                let value = reader.value(STATE_BYTES_MAX)?;
                if value.kind() != field.kind {
                    return Err("workflow_codec_tag");
                }
                Some(value)
            }
            _ => return Err("workflow_codec_tag"),
        };
        values.push(slot);
    }
    reader.finish()?;
    let state = State { values };
    assert_eq!(state_len(&state), bytes.len());
    Ok(state)
}

/// Encodes a delta: the count, then per set the field index and the value. Input: the
/// delta. Output: the bytes, exactly [`delta_len`] long.
pub fn encode_delta(delta: &Delta) -> Vec<u8> {
    let mut out = Vec::with_capacity(delta_len(delta));
    put_len(&mut out, delta.sets.len());
    for (at, value) in &delta.sets {
        out.push(*at);
        put_value(&mut out, value);
    }
    assert_eq!(out.len(), delta_len(delta));
    out
}

/// Decodes a delta for a graph, each set naming a field of the graph with a value of its
/// kind, the bytes bounded by [`DELTA_BYTES_MAX`] so the step's checkpoint fits its event
/// body. Inputs: the graph and the bytes. Output: the delta, or `workflow_delta_field` or a
/// codec refusal.
pub fn decode_delta(graph: &Graph, bytes: &[u8]) -> Result<Delta, &'static str> {
    decode_within(graph, bytes, DELTA_BYTES_MAX)
}

/// Decodes a delta as [`decode_delta`] does, under a caller's own bound on the bytes and on
/// any text in them, so a delta no event carries is bounded by the state alone. Inputs: the
/// graph, the bytes and the most bytes they may take. Output: [`decode_delta`]'s.
pub(crate) fn decode_within(
    graph: &Graph,
    bytes: &[u8],
    max: usize,
) -> Result<Delta, &'static str> {
    if bytes.len() > max {
        return Err("workflow_codec_bounds");
    }
    let mut reader = Reader { bytes, at: 0 };
    let count = reader.count(FIELDS_MAX)?;
    let mut sets = Vec::with_capacity(count);
    for _ in 0..count {
        let at = reader.u8()?;
        let value = reader.value(max)?;
        let fits = graph
            .fields
            .get(usize::from(at))
            .is_some_and(|field| field.kind == value.kind());
        if !fits {
            return Err("workflow_delta_field");
        }
        sets.push((at, value));
    }
    reader.finish()?;
    Ok(Delta { sets })
}

/// The encoded size of a state, computed without encoding it. Input: the state. Output:
/// the byte count.
pub(crate) fn state_len(state: &State) -> usize {
    4 + state
        .values
        .iter()
        .map(|slot| slot_len(slot.as_ref()))
        .sum::<usize>()
}

/// The encoded size of a graph, counted without encoding it. Input: a graph whose
/// conditions are within the depth bound. Output: the byte count `encode_graph` writes.
pub(crate) fn graph_len(graph: &Graph) -> usize {
    let text = |text: &str| 4 + text.len();
    let fields: usize = graph.fields.iter().map(|field| text(&field.name) + 2).sum();
    let blocks: usize = graph
        .blocks
        .iter()
        .map(|block| text(&block.name) + block_kind_len(&block.kind))
        .sum();
    let edges: usize = graph
        .edges
        .iter()
        .map(|edge| 2 + when_len(&edge.when))
        .sum();
    text(&graph.name) + 2 + 4 + fields + 4 + blocks + 4 + edges
}

/// The encoded size of a block kind with its tag. Input: the kind. Output: the byte count.
fn block_kind_len(kind: &BlockKind) -> usize {
    1 + match kind {
        BlockKind::Agent { role: text }
        | BlockKind::Tool { name: text }
        | BlockKind::Check { profile: text }
        | BlockKind::Landing { strategy: text }
        | BlockKind::Sub { workflow: text } => 4 + text.len(),
        BlockKind::AskOwner {
            question,
            options,
            comment_into,
            ..
        } => {
            4 + question.len()
                + 4
                + options.iter().map(|option| 4 + option.len()).sum::<usize>()
                + 1
                + 1
                + usize::from(comment_into.is_some())
        }
        BlockKind::FanOut { .. } => 2,
    }
}

/// The encoded size of a condition with its tag and terms. Input: the condition. Output:
/// the byte count.
fn when_len(when: &When) -> usize {
    1 + match when {
        When::Always => 0,
        When::IsTrue(_) | When::IsFalse(_) | When::NonEmpty(_) | When::Empty(_) => 1,
        When::Lt(..) | When::Ge(..) => 1 + 8,
        When::And(terms) => 4 + terms.iter().map(when_len).sum::<usize>(),
    }
}

/// The encoded size of one state slot. Input: the value, none when unset. Output: the
/// byte count.
pub(crate) fn slot_len(slot: Option<&Value>) -> usize {
    1 + slot.map_or(0, value_len)
}

/// The encoded size of a delta, computed without encoding it. Input: the delta. Output:
/// the byte count.
pub(crate) fn delta_len(delta: &Delta) -> usize {
    4 + delta
        .sets
        .iter()
        .map(|(_, value)| 1 + value_len(value))
        .sum::<usize>()
}

/// The encoded size of one value with its tag. Input: the value. Output: the byte count.
fn value_len(value: &Value) -> usize {
    1 + match value {
        Value::Text(text) => 4 + text.len(),
        Value::U64(_) => 8,
        Value::Bool(_) => 1,
        Value::List(items) => 4 + items.iter().map(|item| 4 + item.len()).sum::<usize>(),
    }
}

/// The tag of a field kind, which is also the tag of a value of that kind. Input: the
/// kind. Output: the tag.
fn kind_tag(kind: Kind) -> u8 {
    match kind {
        Kind::Text => 0,
        Kind::U64 => 1,
        Kind::Bool => 2,
        Kind::List => 3,
    }
}

/// The field kind of a tag. Input: the tag. Output: the kind, or `workflow_codec_tag`.
fn tag_kind(tag: u8) -> Result<Kind, &'static str> {
    match tag {
        0 => Ok(Kind::Text),
        1 => Ok(Kind::U64),
        2 => Ok(Kind::Bool),
        3 => Ok(Kind::List),
        _ => Err("workflow_codec_tag"),
    }
}

/// Writes a length as u32 little-endian. Inputs: the output and the length, which a
/// bounded value always keeps within u32. Output: none.
pub(crate) fn put_len(out: &mut Vec<u8>, length: usize) {
    let length = u32::try_from(length).expect("a bounded length fits u32");
    out.extend_from_slice(&length.to_le_bytes());
}

/// Writes a text with its length. Inputs: the output and the text. Output: none.
pub(crate) fn put_text(out: &mut Vec<u8>, text: &str) {
    put_len(out, text.len());
    out.extend_from_slice(text.as_bytes());
}

/// Writes a value with its kind tag. Inputs: the output and the value. Output: none.
fn put_value(out: &mut Vec<u8>, value: &Value) {
    out.push(kind_tag(value.kind()));
    match value {
        Value::Text(text) => put_text(out, text),
        Value::U64(number) => out.extend_from_slice(&number.to_le_bytes()),
        Value::Bool(flag) => out.push(u8::from(*flag)),
        Value::List(items) => {
            put_len(out, items.len());
            for item in items {
                put_text(out, item);
            }
        }
    }
}

/// Writes a block kind with its tag. Inputs: the output and the kind. Output: none.
fn put_block_kind(out: &mut Vec<u8>, kind: &BlockKind) {
    match kind {
        BlockKind::Agent { role } => {
            out.push(0);
            put_text(out, role);
        }
        BlockKind::Tool { name } => {
            out.push(1);
            put_text(out, name);
        }
        BlockKind::Check { profile } => {
            out.push(2);
            put_text(out, profile);
        }
        BlockKind::AskOwner {
            question,
            options,
            into,
            comment_into,
        } => {
            out.push(3);
            put_text(out, question);
            put_len(out, options.len());
            for option in options {
                put_text(out, option);
            }
            out.push(*into);
            match comment_into {
                None => out.push(0),
                Some(at) => {
                    out.push(1);
                    out.push(*at);
                }
            }
        }
        BlockKind::FanOut { over, block } => {
            out.push(4);
            out.push(*over);
            out.push(*block);
        }
        BlockKind::Landing { strategy } => {
            out.push(5);
            put_text(out, strategy);
        }
        BlockKind::Sub { workflow } => {
            out.push(6);
            put_text(out, workflow);
        }
    }
}

/// Writes a condition with its tag, terms after their count. Inputs: the output and the
/// condition. Output: none.
fn put_when(out: &mut Vec<u8>, when: &When) {
    let (tag, at) = match when {
        When::Always => (0, None),
        When::IsTrue(at) => (1, Some(at)),
        When::IsFalse(at) => (2, Some(at)),
        When::NonEmpty(at) => (3, Some(at)),
        When::Empty(at) => (4, Some(at)),
        When::Lt(at, _) => (5, Some(at)),
        When::Ge(at, _) => (6, Some(at)),
        When::And(_) => (7, None),
    };
    out.push(tag);
    if let Some(at) = at {
        out.push(*at);
    }
    match when {
        When::Lt(_, bound) | When::Ge(_, bound) => out.extend_from_slice(&bound.to_le_bytes()),
        When::And(terms) => {
            put_len(out, terms.len());
            for term in terms {
                put_when(out, term);
            }
        }
        _ => {}
    }
}

/// A bounded reader over encoded bytes: every read checks what remains first.
pub(crate) struct Reader<'b> {
    bytes: &'b [u8],
    at: usize,
}

impl<'b> Reader<'b> {
    /// A reader at the start of the bytes. Input: the bytes. Output: the reader.
    pub(crate) fn new(bytes: &'b [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    /// The bytes not yet read, ending the reader. Output: them.
    pub(crate) fn rest(self) -> &'b [u8] {
        &self.bytes[self.at..]
    }

    /// Takes the next bytes. Input: how many. Output: them, or `workflow_codec_cut`.
    pub(crate) fn take(&mut self, count: usize) -> Result<&'b [u8], &'static str> {
        let end = self.at.checked_add(count).ok_or("workflow_codec_cut")?;
        let taken = self.bytes.get(self.at..end).ok_or("workflow_codec_cut")?;
        self.at = end;
        Ok(taken)
    }

    /// Takes a fixed number of bytes. Output: the array, or `workflow_codec_cut`.
    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], &'static str> {
        let taken = self.take(N)?;
        Ok(<[u8; N]>::try_from(taken).expect("take returns exactly N bytes"))
    }

    /// Takes one byte. Output: it, or `workflow_codec_cut`.
    pub(crate) fn u8(&mut self) -> Result<u8, &'static str> {
        Ok(self.array::<1>()?[0])
    }

    /// Takes a u32 length and refuses it past a bound. Input: the bound. Output: the
    /// length, or `workflow_codec_bounds` or `workflow_codec_cut`.
    pub(crate) fn length(&mut self, max: usize) -> Result<usize, &'static str> {
        let length = u32::from_le_bytes(self.array()?);
        let length = usize::try_from(length).map_err(|_| "workflow_codec_bounds")?;
        if length > max {
            return Err("workflow_codec_bounds");
        }
        Ok(length)
    }

    /// Takes an item count, refused past its bound or past the bytes left, since every
    /// item takes at least one byte. Input: the bound. Output: the count or a refusal.
    fn count(&mut self, max: usize) -> Result<usize, &'static str> {
        let count = self.length(max)?;
        if count > self.bytes.len() - self.at {
            return Err("workflow_codec_cut");
        }
        Ok(count)
    }

    /// Takes a UTF-8 text with its length. Input: the bound on its bytes. Output: the text,
    /// or `workflow_codec_text` or a length refusal.
    pub(crate) fn text(&mut self, max: usize) -> Result<String, &'static str> {
        let length = self.length(max)?;
        let taken = self.take(length)?;
        let text = core::str::from_utf8(taken).map_err(|_| "workflow_codec_text")?;
        Ok(String::from(text))
    }

    /// Takes a value with its kind tag. Input: the bound on any text in it. Output: the
    /// value or a refusal.
    fn value(&mut self, text_max: usize) -> Result<Value, &'static str> {
        Ok(match tag_kind(self.u8()?)? {
            Kind::Text => Value::Text(self.text(text_max)?),
            Kind::U64 => Value::U64(u64::from_le_bytes(self.array()?)),
            Kind::Bool => match self.u8()? {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => return Err("workflow_codec_tag"),
            },
            Kind::List => {
                let count = self.count(LIST_ITEMS_MAX)?;
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    items.push(self.text(text_max)?);
                }
                Value::List(items)
            }
        })
    }

    /// Takes a block kind with its tag. Output: the kind or a refusal.
    fn block_kind(&mut self) -> Result<BlockKind, &'static str> {
        Ok(match self.u8()? {
            0 => BlockKind::Agent {
                role: self.text(NAME_BYTES_MAX)?,
            },
            1 => BlockKind::Tool {
                name: self.text(NAME_BYTES_MAX)?,
            },
            2 => BlockKind::Check {
                profile: self.text(NAME_BYTES_MAX)?,
            },
            3 => {
                let question = self.text(QUESTION_BYTES_MAX)?;
                let count = self.count(ASK_OPTIONS_MAX)?;
                let mut options = Vec::with_capacity(count);
                for _ in 0..count {
                    options.push(self.text(ASK_OPTION_BYTES_MAX)?);
                }
                let into = self.u8()?;
                let comment_into = match self.u8()? {
                    0 => None,
                    1 => Some(self.u8()?),
                    _ => return Err("workflow_codec_tag"),
                };
                BlockKind::AskOwner {
                    question,
                    options,
                    into,
                    comment_into,
                }
            }
            4 => BlockKind::FanOut {
                over: self.u8()?,
                block: self.u8()?,
            },
            5 => BlockKind::Landing {
                strategy: self.text(NAME_BYTES_MAX)?,
            },
            6 => BlockKind::Sub {
                workflow: self.text(NAME_BYTES_MAX)?,
            },
            _ => return Err("workflow_codec_tag"),
        })
    }

    /// Takes a condition with its tag. Input: its depth, 1 at the top. Output: the
    /// condition, or `workflow_codec_bounds` past [`WHEN_DEPTH_MAX`] or another refusal.
    fn when(&mut self, depth: usize) -> Result<When, &'static str> {
        if depth > WHEN_DEPTH_MAX {
            return Err("workflow_codec_bounds");
        }
        Ok(match self.u8()? {
            0 => When::Always,
            1 => When::IsTrue(self.u8()?),
            2 => When::IsFalse(self.u8()?),
            3 => When::NonEmpty(self.u8()?),
            4 => When::Empty(self.u8()?),
            5 => When::Lt(self.u8()?, u64::from_le_bytes(self.array()?)),
            6 => When::Ge(self.u8()?, u64::from_le_bytes(self.array()?)),
            7 => {
                let count = self.count(WHEN_TERMS_MAX)?;
                let mut terms = Vec::with_capacity(count);
                for _ in 0..count {
                    terms.push(self.when(depth + 1)?);
                }
                When::And(terms)
            }
            _ => return Err("workflow_codec_tag"),
        })
    }

    /// Refuses bytes left after the last read. Output: Ok, or `workflow_codec_trailing`.
    pub(crate) fn finish(self) -> Result<(), &'static str> {
        if self.at == self.bytes.len() {
            Ok(())
        } else {
            Err("workflow_codec_trailing")
        }
    }
}
