use crate::codec::graph_len;
use crate::{
    ASK_OPTION_BYTES_MAX, ASK_OPTIONS_MAX, ASK_OPTIONS_MIN, BLOCKS_MAX, EDGES_MAX, END, FIELDS_MAX,
    GRAPH_BYTES_MAX, NAME_BYTES_MAX, QUESTION_BYTES_MAX, START, STEPS_MAX, WHEN_DEPTH_MAX,
    WHEN_TERMS_MAX,
};
use alloc::string::String;
use alloc::vec::Vec;

/// How a block's output for a field joins the field's value: it replaces it, appends to a
/// list, or adds to a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    Replace,
    Append,
    Sum,
}

/// The kind of value a state field holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    U64,
    Bool,
    List,
}

/// One state field a graph declares: its name, its kind and its merge rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldSpec {
    pub name: String,
    pub kind: Kind,
    pub merge: Merge,
}

/// What a block does. An owner question writes its answer into the field `into` and the
/// owner's comment into `comment_into`; a fan-out runs its child block once per item of the
/// list field `over`. Indexes name fields or blocks of the same graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    Agent {
        role: String,
    },
    Tool {
        name: String,
    },
    Check {
        profile: String,
    },
    AskOwner {
        question: String,
        options: Vec<String>,
        into: u8,
        comment_into: Option<u8>,
    },
    FanOut {
        over: u8,
        block: u8,
    },
    Landing {
        strategy: String,
    },
    Sub {
        workflow: String,
    },
}

/// One named block of a graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    pub kind: BlockKind,
}

/// A routing condition over state fields, by field index. An unset Bool reads false, an
/// unset number 0 and an unset text or list empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum When {
    Always,
    IsTrue(u8),
    IsFalse(u8),
    NonEmpty(u8),
    Empty(u8),
    Lt(u8, u64),
    Ge(u8, u64),
    And(Vec<When>),
}

/// One edge between blocks, [`START`] as a source or [`END`] as a target, taken when its
/// condition holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub from: u8,
    pub to: u8,
    pub when: When,
}

/// A workflow graph as data: its name, its step cap, its state fields, its blocks and its
/// edges in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Graph {
    pub name: String,
    pub steps: u16,
    pub fields: Vec<FieldSpec>,
    pub blocks: Vec<Block>,
    pub edges: Vec<Edge>,
}

/// Checks a graph before any run uses it: bounds, names, merge rules, block kinds, edges,
/// conditions, fan-out children, and that every block is reached from START and every
/// non-child block can reach END. Input: the graph. Output: Ok, or the first refusal code.
pub fn validate(graph: &Graph) -> Result<(), &'static str> {
    if graph.blocks.is_empty() {
        return Err("workflow_graph_empty");
    }
    if graph.blocks.len() > BLOCKS_MAX || graph.edges.len() > EDGES_MAX {
        return Err("workflow_graph_too_large");
    }
    if graph.fields.len() > FIELDS_MAX {
        return Err("workflow_field_count");
    }
    if graph.steps == 0 || graph.steps > STEPS_MAX {
        return Err("workflow_steps_bounds");
    }
    names(graph)?;
    for field in &graph.fields {
        let fits = match field.merge {
            Merge::Replace => true,
            Merge::Append => field.kind == Kind::List,
            Merge::Sum => field.kind == Kind::U64,
        };
        if !fits {
            return Err("workflow_merge_kind");
        }
    }
    let children = block_kinds(graph)?;
    for edge in &graph.edges {
        edge_target(graph, edge)?;
        when_fits(graph, &edge.when, 1)?;
    }
    if graph_len(graph) > GRAPH_BYTES_MAX {
        return Err("workflow_graph_too_large");
    }
    let touches_child = |index: u8| bit(index).is_some_and(|b| children & b != 0);
    if graph
        .edges
        .iter()
        .any(|edge| touches_child(edge.from) || touches_child(edge.to))
    {
        return Err("workflow_fan_out_child_edges");
    }
    if !graph.edges.iter().any(|edge| edge.from == START) {
        return Err("workflow_no_start");
    }
    let all = every_block(graph);
    if reached(graph) != all {
        return Err("workflow_unreachable");
    }
    if reaching_end(graph) | children != all {
        return Err("workflow_no_end");
    }
    Ok(())
}

/// Whether a block is the child of a fan-out block of the graph. Inputs: the graph and the
/// block index. Output: true for a child.
pub(crate) fn is_fan_out_child(graph: &Graph, index: u8) -> bool {
    graph
        .blocks
        .iter()
        .any(|block| matches!(block.kind, BlockKind::FanOut { block, .. } if block == index))
}

/// Whether a name is 1 to [`NAME_BYTES_MAX`] bytes of ASCII letters, digits, `-`, `_` and
/// `.`. Input: the name. Output: Ok, or `workflow_name_bounds`.
fn name_fits(name: &str) -> Result<(), &'static str> {
    let fits = (1..=NAME_BYTES_MAX).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    if fits {
        Ok(())
    } else {
        Err("workflow_name_bounds")
    }
}

/// Checks the graph, field and block names for shape, and that no two fields and no two
/// blocks share one. Input: the graph. Output: Ok, or the refusal code.
fn names(graph: &Graph) -> Result<(), &'static str> {
    name_fits(&graph.name)?;
    for field in &graph.fields {
        name_fits(&field.name)?;
    }
    for block in &graph.blocks {
        name_fits(&block.name)?;
    }
    let fields_shared = graph.fields.iter().enumerate().any(|(i, field)| {
        graph.fields[..i]
            .iter()
            .any(|earlier| earlier.name == field.name)
    });
    let blocks_shared = graph.blocks.iter().enumerate().any(|(i, block)| {
        graph.blocks[..i]
            .iter()
            .any(|earlier| earlier.name == block.name)
    });
    if fields_shared || blocks_shared {
        return Err("workflow_name_duplicate");
    }
    Ok(())
}

/// Checks each block's kind against the graph: its names, an owner question's text,
/// options and target fields, a fan-out's list field and child. Input: the graph. Output:
/// the bit set of fan-out child blocks, or the refusal code.
fn block_kinds(graph: &Graph) -> Result<u64, &'static str> {
    let mut children = 0u64;
    for (index, block) in graph.blocks.iter().enumerate() {
        match &block.kind {
            BlockKind::Agent { role: name }
            | BlockKind::Tool { name }
            | BlockKind::Check { profile: name }
            | BlockKind::Landing { strategy: name }
            | BlockKind::Sub { workflow: name } => name_fits(name)?,
            BlockKind::AskOwner {
                question,
                options,
                into,
                comment_into,
            } => ask_owner_fits(graph, question, options, *into, *comment_into)?,
            BlockKind::FanOut { over, block: child } => {
                let over_list = graph
                    .fields
                    .get(usize::from(*over))
                    .is_some_and(|field| field.kind == Kind::List);
                if !over_list {
                    return Err("workflow_fan_out_field");
                }
                let child_fits = usize::from(*child) != index
                    && graph.blocks.get(usize::from(*child)).is_some_and(|target| {
                        !matches!(
                            target.kind,
                            BlockKind::FanOut { .. } | BlockKind::AskOwner { .. }
                        )
                    });
                let Some(child_bit) = bit(*child).filter(|_| child_fits) else {
                    return Err("workflow_fan_out_block");
                };
                children |= child_bit;
            }
        }
    }
    Ok(children)
}

/// Checks an owner question: its text, its option count and option sizes (the questions
/// store bounds), and the fields its answer and comment go to. Inputs: the graph and the
/// block's parts. Output: Ok, or `workflow_ask_question`, `workflow_ask_options` or
/// `workflow_ask_into`.
fn ask_owner_fits(
    graph: &Graph,
    question: &str,
    options: &[String],
    into: u8,
    comment_into: Option<u8>,
) -> Result<(), &'static str> {
    if question.trim().is_empty() || question.len() > QUESTION_BYTES_MAX {
        return Err("workflow_ask_question");
    }
    let options_fit = (ASK_OPTIONS_MIN..=ASK_OPTIONS_MAX).contains(&options.len())
        && options
            .iter()
            .all(|option| (1..=ASK_OPTION_BYTES_MAX).contains(&option.len()));
    if !options_fit {
        return Err("workflow_ask_options");
    }
    let into_fits = graph.fields.get(usize::from(into)).is_some_and(|field| {
        field.merge == Merge::Replace
            && match field.kind {
                Kind::Bool => options.len() == ASK_OPTIONS_MIN,
                Kind::U64 | Kind::Text => true,
                Kind::List => false,
            }
    });
    let comment_fits = comment_into.is_none_or(|at| {
        at != into
            && graph
                .fields
                .get(usize::from(at))
                .is_some_and(|field| field.kind == Kind::Text && field.merge == Merge::Replace)
    });
    if into_fits && comment_fits {
        Ok(())
    } else {
        Err("workflow_ask_into")
    }
}

/// Checks an edge's ends: a block or START as the source, a block or END as the target.
/// Inputs: the graph and the edge. Output: Ok, or `workflow_edge_target`.
fn edge_target(graph: &Graph, edge: &Edge) -> Result<(), &'static str> {
    let count = graph.blocks.len();
    let from_fits = edge.from == START || usize::from(edge.from) < count;
    let to_fits = edge.to == END || usize::from(edge.to) < count;
    if from_fits && to_fits {
        Ok(())
    } else {
        Err("workflow_edge_target")
    }
}

/// Checks a condition: its depth and term count, and that each field it reads exists and
/// has the kind the test needs. Inputs: the graph, the condition and its depth, 1 at the
/// top. Output: Ok, or `workflow_when_bounds` or `workflow_when_field`.
fn when_fits(graph: &Graph, when: &When, depth: usize) -> Result<(), &'static str> {
    if depth > WHEN_DEPTH_MAX {
        return Err("workflow_when_bounds");
    }
    let field = |at: u8, kinds: &[Kind]| {
        let fits = graph
            .fields
            .get(usize::from(at))
            .is_some_and(|field| kinds.contains(&field.kind));
        if fits {
            Ok(())
        } else {
            Err("workflow_when_field")
        }
    };
    match when {
        When::Always => Ok(()),
        When::IsTrue(at) | When::IsFalse(at) => field(*at, &[Kind::Bool]),
        When::NonEmpty(at) | When::Empty(at) => field(*at, &[Kind::List, Kind::Text]),
        When::Lt(at, _) | When::Ge(at, _) => field(*at, &[Kind::U64]),
        When::And(terms) => {
            if terms.is_empty() || terms.len() > WHEN_TERMS_MAX {
                return Err("workflow_when_bounds");
            }
            terms
                .iter()
                .try_for_each(|term| when_fits(graph, term, depth + 1))
        }
    }
}

/// The bit of a block index in a block set, none for START, END or past the bound. Input:
/// the index. Output: the bit.
fn bit(index: u8) -> Option<u64> {
    if usize::from(index) < BLOCKS_MAX {
        Some(1u64 << index)
    } else {
        None
    }
}

/// The set of every block of a graph. Input: the graph. Output: the bit set.
fn every_block(graph: &Graph) -> u64 {
    assert!(graph.blocks.len() <= BLOCKS_MAX);
    match graph.blocks.len() {
        BLOCKS_MAX => u64::MAX,
        count => (1u64 << count) - 1,
    }
}

/// The blocks reached from START along edges and from a reached fan-out to its child.
/// Input: a graph whose edge ends are checked. Output: the bit set.
fn reached(graph: &Graph) -> u64 {
    let mut set = 0u64;
    for edge in graph.edges.iter().filter(|edge| edge.from == START) {
        set |= bit(edge.to).unwrap_or(0);
    }
    for _ in 0..=graph.blocks.len() {
        let before = set;
        for edge in &graph.edges {
            let from = bit(edge.from).unwrap_or(0);
            if set & from != 0 {
                set |= bit(edge.to).unwrap_or(0);
            }
        }
        for (index, block) in graph.blocks.iter().enumerate() {
            if let BlockKind::FanOut { block: child, .. } = block.kind
                && set & (1u64 << index) != 0
            {
                set |= bit(child).unwrap_or(0);
            }
        }
        if set == before {
            return set;
        }
    }
    unreachable!("each pass adds a block or stops, so the passes stay within the blocks")
}

/// The blocks from which some path of edges reaches END. Input: a graph whose edge ends are
/// checked. Output: the bit set.
fn reaching_end(graph: &Graph) -> u64 {
    let mut set = 0u64;
    for edge in graph.edges.iter().filter(|edge| edge.to == END) {
        set |= bit(edge.from).unwrap_or(0);
    }
    for _ in 0..=graph.blocks.len() {
        let before = set;
        for edge in &graph.edges {
            let to = bit(edge.to).unwrap_or(0);
            if set & to != 0 {
                set |= bit(edge.from).unwrap_or(0);
            }
        }
        if set == before {
            return set;
        }
    }
    unreachable!("each pass adds a block or stops, so the passes stay within the blocks")
}

#[cfg(test)]
mod bounds_tests {
    use super::{NAME_BYTES_MAX, name_fits};

    #[test]
    fn a_name_is_ascii_within_its_bytes() {
        let longest = "a".repeat(NAME_BYTES_MAX);
        for name in ["a", "A-9_.", longest.as_str()] {
            assert_eq!(name_fits(name), Ok(()), "{name:?}");
        }
        let over = "a".repeat(NAME_BYTES_MAX + 1);
        for name in ["", "a b", "a/b", "é", "a\n", over.as_str()] {
            assert_eq!(name_fits(name), Err("workflow_name_bounds"), "{name:?}");
        }
    }
}
