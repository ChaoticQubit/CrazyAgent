#![allow(dead_code)]

use crazyagent_plugin_workflow::*;

pub const IMPLEMENT: u8 = 0;
pub const CHECK: u8 = 1;
pub const PASSED: u8 = 0;
pub const ATTEMPTS: u8 = 1;

pub const DIAGNOSE: u8 = 0;
pub const PROBE: u8 = 1;
pub const PLAN: u8 = 2;
pub const NEEDS_PROBE: u8 = 0;

pub const MASTER: u8 = 0;
pub const LEADS: u8 = 1;
pub const LEAD: u8 = 2;
pub const SPAWNS: u8 = 0;

pub const APPROVE: u8 = 0;
pub const APPROVED: u8 = 0;
pub const NOTE: u8 = 1;

/// A field spec. Inputs: the name, kind and merge rule. Output: the spec.
pub fn field(name: &str, kind: Kind, merge: Merge) -> FieldSpec {
    FieldSpec {
        name: name.into(),
        kind,
        merge,
    }
}

/// An agent block. Inputs: the block name and its role. Output: the block.
pub fn agent(name: &str, role: &str) -> Block {
    Block {
        name: name.into(),
        kind: BlockKind::Agent { role: role.into() },
    }
}

/// An edge. Inputs: the source, the target and its condition. Output: the edge.
pub fn edge(from: u8, to: u8, when: When) -> Edge {
    Edge { from, to, when }
}

/// A graph with the default step cap. Inputs: its fields, blocks and edges. Output: the graph.
pub fn graph(fields: Vec<FieldSpec>, blocks: Vec<Block>, edges: Vec<Edge>) -> Graph {
    Graph {
        name: "test".into(),
        steps: STEPS_DEFAULT,
        fields,
        blocks,
        edges,
    }
}

/// An empty state for a graph. Input: the graph. Output: one unset value per field.
pub fn empty(graph: &Graph) -> State {
    State {
        values: vec![None; graph.fields.len()],
    }
}

/// START, a, b, END with no fields.
pub fn two_block_graph() -> Graph {
    graph(
        vec![],
        vec![agent("a", "lead"), agent("b", "lead")],
        vec![
            edge(START, 0, When::Always),
            edge(0, 1, When::Always),
            edge(1, END, When::Always),
        ],
    )
}

/// The implement and check loop of the fix pipeline.
pub fn check_loop_graph() -> Graph {
    graph(
        vec![
            field("passed", Kind::Bool, Merge::Replace),
            field("attempts", Kind::U64, Merge::Sum),
        ],
        vec![
            agent("implement", "lead"),
            Block {
                name: "check".into(),
                kind: BlockKind::Check {
                    profile: "project.default".into(),
                },
            },
        ],
        vec![
            edge(START, IMPLEMENT, When::Always),
            edge(IMPLEMENT, CHECK, When::Always),
            edge(
                CHECK,
                IMPLEMENT,
                When::And(vec![When::IsFalse(PASSED), When::Lt(ATTEMPTS, 3)]),
            ),
            edge(CHECK, END, When::IsTrue(PASSED)),
        ],
    )
}

/// diagnose goes to probe when a probe is needed, else to plan; probe goes to plan.
pub fn fix_shape_graph() -> Graph {
    graph(
        vec![field("needs_probe", Kind::Bool, Merge::Replace)],
        vec![
            agent("diagnose", "master"),
            agent("probe", "master"),
            agent("plan", "master"),
        ],
        vec![
            edge(START, DIAGNOSE, When::Always),
            edge(DIAGNOSE, PROBE, When::IsTrue(NEEDS_PROBE)),
            edge(DIAGNOSE, PLAN, When::Always),
            edge(PROBE, PLAN, When::Always),
            edge(PLAN, END, When::Always),
        ],
    )
}

/// A master that fans out over its spawns to one lead block, then comes back.
pub fn fan_out_graph() -> Graph {
    graph(
        vec![field("spawns", Kind::List, Merge::Replace)],
        vec![
            agent("master", "master"),
            Block {
                name: "leads".into(),
                kind: BlockKind::FanOut {
                    over: SPAWNS,
                    block: LEAD,
                },
            },
            agent("lead", "lead"),
        ],
        vec![
            edge(START, MASTER, When::Always),
            edge(MASTER, LEADS, When::NonEmpty(SPAWNS)),
            edge(MASTER, END, When::Always),
            edge(LEADS, MASTER, When::Always),
        ],
    )
}

/// One owner approval writing into `approved` with its comment in `note`.
pub fn approve_graph() -> Graph {
    graph(
        vec![
            field("approved", Kind::Bool, Merge::Replace),
            field("note", Kind::Text, Merge::Replace),
        ],
        vec![Block {
            name: "approve".into(),
            kind: BlockKind::AskOwner {
                question: "Land these changes?".into(),
                options: vec!["Land".into(), "Hold".into()],
                into: APPROVED,
                comment_into: Some(NOTE),
            },
        }],
        vec![
            edge(START, APPROVE, When::Always),
            edge(APPROVE, END, When::Always),
        ],
    )
}

/// One List field merged by Append.
pub fn list_graph() -> Graph {
    graph(
        vec![field("items", Kind::List, Merge::Append)],
        vec![agent("a", "lead")],
        vec![edge(START, 0, When::Always), edge(0, END, When::Always)],
    )
}

/// The most Text fields a graph may hold, each merged by Replace.
pub fn text_graph() -> Graph {
    let fields = (0..FIELDS_MAX)
        .map(|i| field(&format!("f{i}"), Kind::Text, Merge::Replace))
        .collect();
    graph(
        fields,
        vec![agent("a", "lead")],
        vec![edge(START, 0, When::Always), edge(0, END, When::Always)],
    )
}
