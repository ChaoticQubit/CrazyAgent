use std::collections::BTreeMap;
use std::sync::OnceLock;

use crate::engine::EngineError;
use crate::engine::owner::failure;
use crate::sdk_emit::{Append, EngineEmits, TxLog};
use crate::sdk_storage::StorageProvider;
use bus_gateway::{Gateway, Grants, Switches};
use crazyagent_plugin_workflow::{
    BLOCKS_MAX, Block, BlockKind, EDGES_MAX, END, Edge, FIELDS_MAX, FieldSpec, GRAPH_BYTES_MAX,
    Graph, Kind, Merge, START, STEPS_DEFAULT, When, decode_graph, encode_graph, validate,
};
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use rusqlite::{Connection, Transaction};
use sdk::Refusal;
use sdk::generated::workflow;
use sdk::generated::workflow_graphs::{LoadedGraph, Provide};
use sdk_host::{Bound, Providers};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The most bytes of one graph file, checked before it is parsed.
pub const FILE_BYTES_MAX: usize = 65_536;

/// The names of the bundled graphs, in the order `bundled` keeps them.
const BUNDLED_NAMES: [&str; 2] = ["team", "fix"];

/// The bundled graph files, in `BUNDLED_NAMES` order.
const BUNDLED_FILES: [&str; 2] = [
    include_str!("sdk_workflow/graphs/team.toml"),
    include_str!("sdk_workflow/graphs/fix.toml"),
];

/// The plugin the graphs provider serves: the workflow runtime, and no other plugin.
const WORKFLOW_PLUGIN: &str = "workflow";

/// The most bytes of a graph name a plugin may ask for, the head's workflow bound.
const GRAPH_NAME_BYTES_MAX: usize = crazyagent_plugin_workflow::HEAD_WORKFLOW_BYTES_MAX;

/// The edge end name that stands for the start of a run.
const START_NAME: &str = "start";

/// The edge end name that stands for the end of a run.
const END_NAME: &str = "end";

/// Reads one graph file: refuses it over [`FILE_BYTES_MAX`] before parsing, parses the TOML
/// with unknown keys refused, resolves block and field names to indexes, fills the default
/// step cap, validates the graph and encodes it. Input: the file text. Output: the encoded
/// graph, or `workflow_file_too_large`, `workflow_file_toml` or a validation code, which
/// includes `workflow_graph_too_large` for an encoding past the plugin's graph bound.
pub fn read_graph(text: &str) -> Result<Vec<u8>, EngineError> {
    if text.len() > FILE_BYTES_MAX {
        return Err(failure("workflow_file_too_large"));
    }
    let file: File = toml::from_str(text).map_err(|_| failure("workflow_file_toml"))?;
    let graph = file.graph().map_err(failure)?;
    validate(&graph).map_err(failure)?;
    let bytes = encode_graph(&graph);
    assert!(bytes.len() <= GRAPH_BYTES_MAX);
    assert_eq!(decode_graph(&bytes).as_ref(), Ok(&graph));
    Ok(bytes)
}

/// One bundled graph, read and encoded once per engine run. Input: its name, `team` or
/// `fix`. Output: the encoded graph, or none for another name.
pub fn bundled(name: &str) -> Option<&'static [u8]> {
    bundled_with_hash(name).map(|(bytes, _)| bytes.as_slice())
}

/// One bundled graph with the SHA-256 of its encoding, both made once per engine run.
/// Input: its name. Output: the encoded graph and its hash, or none for another name.
fn bundled_with_hash(name: &str) -> Option<&'static (Vec<u8>, [u8; 32])> {
    static GRAPHS: OnceLock<[(Vec<u8>, [u8; 32]); 2]> = OnceLock::new();
    let at = BUNDLED_NAMES.iter().position(|known| *known == name)?;
    let graphs = GRAPHS.get_or_init(|| {
        BUNDLED_FILES.map(|text| {
            let bytes = read_graph(text).expect("a bundled graph reads and validates");
            let hash: [u8; 32] = Sha256::digest(&bytes).into();
            (bytes, hash)
        })
    });
    Some(&graphs[at])
}

/// Whether a graph name is 1 to [`GRAPH_NAME_BYTES_MAX`] bytes of ASCII letters, digits,
/// `-` and `_`, so no name can reach a path. Input: the name. Output: the answer.
fn graph_name_ok(name: &str) -> bool {
    (1..=GRAPH_NAME_BYTES_MAX).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The engine's provider of `workflow_graphs.load`: it hands the workflow runtime a graph by
/// name, never by path, with the hash a run keeps to see its graph change.
pub struct Graphs;

impl Provide for Graphs {
    fn load(&self, caller: &'static str, name: String) -> Result<Option<LoadedGraph>, Refusal> {
        if caller != WORKFLOW_PLUGIN {
            return Err(Refusal::Rejected {
                code: "workflow_graphs_caller".to_owned(),
            });
        }
        if !graph_name_ok(&name) {
            return Err(Refusal::Rejected {
                code: "workflow_graphs_name".to_owned(),
            });
        }
        let Some((bytes, hash)) = bundled_with_hash(&name) else {
            return Ok(None);
        };
        assert!(bytes.len() <= GRAPH_BYTES_MAX);
        Ok(Some(LoadedGraph {
            bytes: bytes.clone(),
            hash: hash.to_vec(),
        }))
    }
}

/// Runs one resume tick as the engine, in a transaction of its own that the engine writes
/// as itself: the workflow plugin sends what its pending runs owe, and the head writes and
/// the events commit together after the log's health check. Inputs: the store, the grants,
/// the plugin switches and the time the events carry. Output: how many runs still owe
/// events, or the store's, the log's or the plugin's refusal as an engine code.
pub fn resume_entry(
    db: &mut Connection,
    grants: &Grants,
    switches: &dyn Switches,
    at_ms: u64,
) -> Result<u32, EngineError> {
    let tx = db
        .transaction()
        .map_err(|_| failure("workflow_drive_store"))?;
    let log = TxLog::new(&tx, Append::Own);
    let still = resume_in(&tx, &log, grants, switches, at_ms)?;
    commit_checked(&log)?;
    drop(log);
    tx.commit().map_err(|_| failure("workflow_drive_store"))?;
    Ok(still)
}

/// Calls `workflow.resume` as the engine inside a given transaction and log: storage writes
/// and emits both go through the log. Inputs: the transaction, its log, the grants, the
/// plugin switches and the time the events carry. Output: how many runs still owe events,
/// or the plugin's refusal as an engine code.
pub(crate) fn resume_in<'a, 'c>(
    tx: &'a Transaction<'c>,
    log: &TxLog<'a, 'c>,
    grants: &Grants,
    switches: &dyn Switches,
    at_ms: u64,
) -> Result<u32, EngineError> {
    let refusals = crate::sdk_slice::EngineRefusals::new();
    let storage = StorageProvider::writing(tx, log, at_ms, &BUNDLED_GRANTS, &PERMISSIONS);
    let emits = EngineEmits::new(log, at_ms);
    let gateway = Gateway::new(grants, &refusals, switches).with_emits(&emits);
    let absent = &crate::security_caps::Absent;
    let providers = Providers {
        context_rows: absent,
        editor: absent,
        events: absent,
        fs: absent,
        message_rows: absent,
        model_rows: absent,
        net: absent,
        process: &crate::sdk_install::InstallCaps::UNREGISTERED,
        project_rows: absent,
        sandbox: absent,
        secrets: absent,
        service: absent,
        settings: absent,
        storage: &storage,
        update: absent,
        workflow_graphs: &Graphs,
    };
    let resumed = gateway.bind_for(WORKFLOW_PLUGIN, &workflow::RESUME, |caller| {
        crazyagent_plugin_workflow::serve::resume(&Bound::new(caller, &providers))
    });
    resumed.map_err(|refusal| match refusal {
        Refusal::Rejected { code } | Refusal::Failed { code } => failure(&code),
        _ => failure("workflow_drive_refused"),
    })
}

/// Refuses to commit an entry's transaction whose log was poisoned, so a failed savepoint
/// close or autocommit fails the request with nothing committed. Input: the log. Output:
/// Ok, or `plugin_emit_log_poisoned`.
pub(crate) fn commit_checked(log: &TxLog<'_, '_>) -> Result<(), EngineError> {
    log.healthy()
}

/// A graph file as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    workflow: String,
    steps: Option<u16>,
    #[serde(default)]
    state: BTreeMap<String, FieldFile>,
    blocks: BTreeMap<String, BlockFile>,
    #[serde(default)]
    edges: Vec<EdgeFile>,
}

/// One state field as written; the merge rule defaults to replace.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FieldFile {
    kind: KindWord,
    #[serde(default)]
    merge: MergeWord,
}

/// A field kind as written.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum KindWord {
    Text,
    U64,
    Bool,
    List,
}

/// A merge rule as written.
#[derive(Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "snake_case")]
enum MergeWord {
    #[default]
    Replace,
    Append,
    Sum,
}

/// A block as written, its kind as the one key of its table.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum BlockFile {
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
        into: String,
        #[serde(default)]
        comment_into: Option<String>,
    },
    FanOut {
        over: String,
        block: String,
    },
    Landing {
        strategy: String,
    },
    Sub {
        workflow: String,
    },
}

/// An edge as written, by block names; no `when` means always.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EdgeFile {
    from: String,
    to: String,
    #[serde(default)]
    when: Option<WhenFile>,
}

/// A condition as written, by field names.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum WhenFile {
    IsTrue(String),
    IsFalse(String),
    NonEmpty(String),
    Empty(String),
    Lt(String, u64),
    Ge(String, u64),
    All(Vec<WhenFile>),
}

impl File {
    /// Builds the plugin's graph: fields and blocks in name order, every name resolved to
    /// its index. Output: the graph, or the refusal code of a count past its bound, a
    /// reserved block name, or a name that names nothing.
    fn graph(self) -> Result<Graph, &'static str> {
        if self.state.len() > FIELDS_MAX {
            return Err("workflow_field_count");
        }
        if self.blocks.len() > BLOCKS_MAX || self.edges.len() > EDGES_MAX {
            return Err("workflow_graph_too_large");
        }
        if self
            .blocks
            .keys()
            .any(|name| name == START_NAME || name == END_NAME)
        {
            return Err("workflow_name_reserved");
        }
        let field_names: Vec<&str> = self.state.keys().map(String::as_str).collect();
        let block_names: Vec<&str> = self.blocks.keys().map(String::as_str).collect();
        let field = |name: &str, refusal: &'static str| index(&field_names, name).ok_or(refusal);
        let block = |name: &str, refusal: &'static str| index(&block_names, name).ok_or(refusal);
        let fields = self
            .state
            .iter()
            .map(|(name, spec)| FieldSpec {
                name: name.clone(),
                kind: spec.kind.into(),
                merge: spec.merge.into(),
            })
            .collect();
        let mut blocks = Vec::with_capacity(self.blocks.len());
        for (name, kind) in &self.blocks {
            let kind = match kind {
                BlockFile::Agent { role } => BlockKind::Agent { role: role.clone() },
                BlockFile::Tool { name } => BlockKind::Tool { name: name.clone() },
                BlockFile::Check { profile } => BlockKind::Check {
                    profile: profile.clone(),
                },
                BlockFile::AskOwner {
                    question,
                    options,
                    into,
                    comment_into,
                } => BlockKind::AskOwner {
                    question: question.clone(),
                    options: options.clone(),
                    into: field(into, "workflow_ask_into")?,
                    comment_into: comment_into
                        .as_deref()
                        .map(|name| field(name, "workflow_ask_into"))
                        .transpose()?,
                },
                BlockFile::FanOut { over, block: child } => BlockKind::FanOut {
                    over: field(over, "workflow_fan_out_field")?,
                    block: block(child, "workflow_fan_out_block")?,
                },
                BlockFile::Landing { strategy } => BlockKind::Landing {
                    strategy: strategy.clone(),
                },
                BlockFile::Sub { workflow } => BlockKind::Sub {
                    workflow: workflow.clone(),
                },
            };
            blocks.push(Block {
                name: name.clone(),
                kind,
            });
        }
        let mut edges = Vec::with_capacity(self.edges.len());
        for edge in &self.edges {
            let from = match edge.from.as_str() {
                START_NAME => START,
                name => block(name, "workflow_edge_target")?,
            };
            let to = match edge.to.as_str() {
                END_NAME => END,
                name => block(name, "workflow_edge_target")?,
            };
            let when = match &edge.when {
                None => When::Always,
                Some(when) => when.resolve(&field_names, 1)?,
            };
            edges.push(Edge { from, to, when });
        }
        Ok(Graph {
            name: self.workflow,
            steps: self.steps.unwrap_or(STEPS_DEFAULT),
            fields,
            blocks,
            edges,
        })
    }
}

impl WhenFile {
    /// Resolves a written condition's field names to indexes, refusing nesting past the
    /// plugin's bound before it recurses. Inputs: the field names in index order and the
    /// depth, 1 at the top. Output: the condition, or `workflow_when_field` or
    /// `workflow_when_bounds`.
    fn resolve(&self, fields: &[&str], depth: usize) -> Result<When, &'static str> {
        if depth > crazyagent_plugin_workflow::WHEN_DEPTH_MAX {
            return Err("workflow_when_bounds");
        }
        let field = |name: &str| index(fields, name).ok_or("workflow_when_field");
        Ok(match self {
            Self::IsTrue(name) => When::IsTrue(field(name)?),
            Self::IsFalse(name) => When::IsFalse(field(name)?),
            Self::NonEmpty(name) => When::NonEmpty(field(name)?),
            Self::Empty(name) => When::Empty(field(name)?),
            Self::Lt(name, bound) => When::Lt(field(name)?, *bound),
            Self::Ge(name, bound) => When::Ge(field(name)?, *bound),
            Self::All(terms) => {
                if terms.len() > crazyagent_plugin_workflow::WHEN_TERMS_MAX {
                    return Err("workflow_when_bounds");
                }
                When::And(
                    terms
                        .iter()
                        .map(|term| term.resolve(fields, depth + 1))
                        .collect::<Result<_, _>>()?,
                )
            }
        })
    }
}

impl From<KindWord> for Kind {
    fn from(word: KindWord) -> Self {
        match word {
            KindWord::Text => Self::Text,
            KindWord::U64 => Self::U64,
            KindWord::Bool => Self::Bool,
            KindWord::List => Self::List,
        }
    }
}

impl From<MergeWord> for Merge {
    fn from(word: MergeWord) -> Self {
        match word {
            MergeWord::Replace => Self::Replace,
            MergeWord::Append => Self::Append,
            MergeWord::Sum => Self::Sum,
        }
    }
}

/// The index of a name among names at most 64 long. Inputs: the names and the name.
/// Output: the index, or none.
fn index(names: &[&str], name: &str) -> Option<u8> {
    assert!(names.len() <= usize::from(u8::MAX));
    names
        .iter()
        .position(|known| *known == name)
        .map(|at| u8::try_from(at).expect("the bounded count fits u8"))
}

#[cfg(test)]
mod tests;
