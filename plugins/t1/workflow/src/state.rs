use crate::codec::{delta_len, slot_len, state_len};
use crate::graph::{Block, BlockKind, Graph, Kind, Merge};
use crate::{DELTA_BYTES_MAX, LIST_ITEMS_MAX, STATE_BYTES_MAX};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// One state field's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Text(String),
    U64(u64),
    Bool(bool),
    List(Vec<String>),
}

impl Value {
    /// The kind of field this value fits. Output: the kind.
    pub fn kind(&self) -> Kind {
        match self {
            Self::Text(_) => Kind::Text,
            Self::U64(_) => Kind::U64,
            Self::Bool(_) => Kind::Bool,
            Self::List(_) => Kind::List,
        }
    }
}

/// A run's state: one value per field of its graph, in field order, unset until a block
/// writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub values: Vec<Option<Value>>,
}

/// What one block wrote: values for fields, by field index, each field at most once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub sets: Vec<(u8, Value)>,
}

/// Joins a block's delta into a run's state by each field's merge rule, all or nothing,
/// the delta bounded by [`DELTA_BYTES_MAX`] so the step's checkpoint fits its event body.
/// Inputs: the validated graph, the state of that graph and the delta. Output: Ok with the
/// state changed, or `workflow_delta_too_large`, `workflow_delta_field`,
/// `workflow_list_full`, `workflow_sum_overflow`, `workflow_merge_kind` or
/// `workflow_state_too_large` with the state unchanged.
pub fn merge(graph: &Graph, state: &mut State, delta: &Delta) -> Result<(), &'static str> {
    merge_within(graph, state, delta, DELTA_BYTES_MAX)
}

/// Joins a delta into a run's state as [`merge`] does, under a caller's own bound on the
/// delta, so a delta no event carries is bounded by the state alone. Inputs: the validated
/// graph, the state of that graph, the delta and the most bytes the delta may encode to.
/// Output: [`merge`]'s.
pub(crate) fn merge_within(
    graph: &Graph,
    state: &mut State,
    delta: &Delta,
    max: usize,
) -> Result<(), &'static str> {
    assert_eq!(
        state.values.len(),
        graph.fields.len(),
        "a state has one value per field of its graph"
    );
    if delta_len(delta) > max {
        return Err("workflow_delta_too_large");
    }
    let mut staged: Vec<(usize, Value)> = Vec::with_capacity(delta.sets.len());
    for (at, value) in &delta.sets {
        let at = usize::from(*at);
        let Some(field) = graph.fields.get(at) else {
            return Err("workflow_delta_field");
        };
        if value.kind() != field.kind || staged.iter().any(|(seen, _)| *seen == at) {
            return Err("workflow_delta_field");
        }
        staged.push((at, merged(field.merge, state.values[at].as_ref(), value)?));
    }
    let mut length = state_len(state);
    for (at, value) in &staged {
        length = length - slot_len(state.values[*at].as_ref()) + slot_len(Some(value));
    }
    if length > STATE_BYTES_MAX {
        return Err("workflow_state_too_large");
    }
    for (at, value) in staged {
        state.values[at] = Some(value);
    }
    assert_eq!(state_len(state), length);
    assert!(length <= STATE_BYTES_MAX);
    Ok(())
}

/// Maps the owner's answer to an owner question block into one delta: the field `into`
/// gets true for the first option (Bool), the pick (U64) or the option text (Text), and the
/// comment goes to `comment_into` when the block names one. Inputs: the graph, the block,
/// the pick and the comment. Output: the delta, or `workflow_ask_block`, `workflow_ask_pick`
/// or `workflow_ask_into`.
pub fn answer_delta(
    graph: &Graph,
    block: u8,
    pick: u16,
    comment: Option<String>,
) -> Result<Delta, &'static str> {
    let Some(Block {
        kind:
            BlockKind::AskOwner {
                options,
                into,
                comment_into,
                ..
            },
        ..
    }) = graph.blocks.get(usize::from(block))
    else {
        return Err("workflow_ask_block");
    };
    let Some(option) = options.get(usize::from(pick)) else {
        return Err("workflow_ask_pick");
    };
    let Some(field) = graph.fields.get(usize::from(*into)) else {
        return Err("workflow_ask_into");
    };
    let value = match field.kind {
        Kind::Bool => Value::Bool(pick == 0),
        Kind::U64 => Value::U64(u64::from(pick)),
        Kind::Text => Value::Text(option.clone()),
        Kind::List => return Err("workflow_ask_into"),
    };
    let mut sets = vec![(*into, value)];
    if let (Some(at), Some(text)) = (comment_into, comment) {
        sets.push((*at, Value::Text(text)));
    }
    Ok(Delta { sets })
}

/// One field's value after a merge. Inputs: the field's rule, its value before and the
/// written value of the field's kind. Output: the value, or `workflow_list_full`,
/// `workflow_sum_overflow` or `workflow_merge_kind`.
fn merged(rule: Merge, before: Option<&Value>, value: &Value) -> Result<Value, &'static str> {
    match (rule, before, value) {
        (Merge::Replace, _, Value::List(items)) if items.len() > LIST_ITEMS_MAX => {
            Err("workflow_list_full")
        }
        (Merge::Replace, _, _) => Ok(value.clone()),
        (Merge::Append, None, Value::List(added)) => {
            merged(Merge::Replace, None, &Value::List(added.clone()))
        }
        (Merge::Append, Some(Value::List(kept)), Value::List(added)) => {
            if kept.len() + added.len() > LIST_ITEMS_MAX {
                return Err("workflow_list_full");
            }
            let mut items = Vec::with_capacity(kept.len() + added.len());
            items.extend_from_slice(kept);
            items.extend_from_slice(added);
            Ok(Value::List(items))
        }
        (Merge::Sum, None, Value::U64(added)) => Ok(Value::U64(*added)),
        (Merge::Sum, Some(Value::U64(kept)), Value::U64(added)) => kept
            .checked_add(*added)
            .map(Value::U64)
            .ok_or("workflow_sum_overflow"),
        _ => Err("workflow_merge_kind"),
    }
}
