use crate::STATE_BYTES_MAX;
use crate::ask;
use crate::codec::{decode_graph, decode_within, encode_state};
use crate::graph::Graph;
use crate::head::{
    EndReason, Head, PROJECT_BYTES_MAX, Pending, decode_head, encode_head, head_identity,
    pause_encoded,
};
use crate::recovery::{self, cancel, recovery_banner, recovery_dismiss, recovery_retry};
use crate::transit::{self, Caller, Event, NOT_LIVE, UNKNOWN};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::workflow::{
    self, BlockDone, Emitted, Outcome, RecoveryBanner, RunItem, RunPage, RunView,
    WorkflowBlockStarted, WorkflowRunEnded, WorkflowRunStarted, WorkflowStepped,
};
use sdk::generated::{storage, workflow_graphs};

/// The most runs alive at once; the next start is refused.
pub const RUNS_LIVE_MAX: u64 = 256;

/// The most runs one `workflow.runs` page lists.
pub const RUNS_PAGE_MAX: u16 = 64;

/// The record counting the live runs.
const COUNT_KEY: &str = "runs/count";

/// The record holding the next run id.
const NEXT_KEY: &str = "runs/next";

/// The start of every head record's key.
const RUN_PREFIX: &str = "run/";

/// Why a run whose graph changed under it is paused.
pub(crate) const GRAPH_CHANGED: &str = "workflow_graph_changed";

/// The refusal the engine's emit budget gives a batch it does not take.
const EMIT_BUDGET: &str = "capability_emit_budget";

/// The most `storage.keys` pages one walk over the head records reads: the live runs and
/// the two counters and the two recovery records, 64 keys a page.
pub(crate) const KEY_PAGES_MAX: usize = 5;

const _: () = assert!(KEY_PAGES_MAX * sdk::LIST_ITEMS_MAX >= RUNS_LIVE_MAX as usize + 5);

/// The `Rejected` refusal of a code. Input: the code. Output: the refusal.
pub(crate) fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}

/// The `Failed` refusal of a code. Input: the code. Output: the refusal.
pub(crate) fn failed(code: &str) -> Refusal {
    Refusal::Failed { code: code.into() }
}

/// The key of a run's head, its id zero-padded so keys sort as the ids do. Input: the run.
/// Output: the key.
pub(crate) fn run_key(run: u64) -> String {
    format!("{RUN_PREFIX}{run:020}")
}

/// The run a head key names. Input: the key. Output: the run, or none for another key.
pub(crate) fn key_run(key: &str) -> Option<u64> {
    let digits = key.strip_prefix(RUN_PREFIX)?;
    (digits.len() == 20).then(|| digits.parse().ok()).flatten()
}

/// Reads a counter record, 0 when it was never written. Inputs: the host and the key.
/// Output: the value, `workflow_codec_bounds` for a record of another size, or the bus
/// refusal.
fn read_counter(host: &dyn sdk::Host, key: &str) -> Result<u64, Refusal> {
    match storage::get(host, key.into())? {
        None => Ok(0),
        Some(bytes) => {
            let bytes: [u8; 8] = bytes
                .as_slice()
                .try_into()
                .map_err(|_| failed("workflow_codec_bounds"))?;
            Ok(u64::from_le_bytes(bytes))
        }
    }
}

/// Writes a counter record. Inputs: the host, the key and the value. Output: Ok, or the
/// bus refusal.
fn write_counter(host: &dyn sdk::Host, key: &str, value: u64) -> Result<(), Refusal> {
    storage::put(host, key.into(), value.to_le_bytes().to_vec())
}

/// A graph as the engine hands it over: decoded, with the hash a run keeps.
pub(crate) struct Loaded {
    pub(crate) graph: Graph,
    pub(crate) hash: [u8; 32],
}

/// Loads a graph by name through `workflow_graphs.load`. Inputs: the host and the name.
/// Output: the graph, none for an unknown name, `workflow_codec_bounds` for a hash that is
/// not 32 bytes, a graph codec refusal, or the bus refusal.
pub(crate) fn load(host: &dyn sdk::Host, name: &str) -> Result<Option<Loaded>, Refusal> {
    let Some(loaded) = workflow_graphs::load(host, name.into())? else {
        return Ok(None);
    };
    let graph = decode_graph(&loaded.bytes).map_err(failed)?;
    let hash: [u8; 32] = loaded
        .hash
        .as_slice()
        .try_into()
        .map_err(|_| failed("workflow_codec_bounds"))?;
    Ok(Some(Loaded { graph, hash }))
}

/// The index of a block named in a call. Inputs: the graph and the name. Output: the
/// index, or none for a name the graph has no block of.
fn block_index(graph: &Graph, name: &str) -> Option<u8> {
    let at = graph.blocks.iter().position(|block| block.name == name)?;
    Some(u8::try_from(at).expect("a graph holds at most 64 blocks"))
}

/// The SDK outcome of a transit outcome, and back. Input: the outcome. Output: it.
fn from_outcome(outcome: transit::Outcome) -> Outcome {
    match outcome {
        transit::Outcome::Done => Outcome::Done,
        transit::Outcome::Failed => Outcome::Failed,
        transit::Outcome::Refused => Outcome::Refused,
    }
}

/// The transit outcome of an SDK outcome. Input: the outcome. Output: it.
fn to_outcome(outcome: Outcome) -> transit::Outcome {
    match outcome {
        Outcome::Done => transit::Outcome::Done,
        Outcome::Failed => transit::Outcome::Failed,
        Outcome::Refused => transit::Outcome::Refused,
    }
}

/// The events of a transition as the plugin emits them, block indexes named and a
/// checkpoint's delta written as base64 text. Inputs: the graph, the run, its project, its
/// gaps for an end, and the events. Output: the batch.
pub(crate) fn emitted(
    graph: &Graph,
    run: u64,
    project: &str,
    gaps: u32,
    events: Vec<Event>,
) -> Vec<Emitted> {
    let name = |block: u8| graph.blocks[usize::from(block)].name.clone();
    let batch: Vec<Emitted> = events
        .into_iter()
        .map(|event| match event {
            Event::RunStarted { workflow } => Emitted::WorkflowRunStarted(WorkflowRunStarted {
                run,
                project: project.into(),
                workflow,
            }),
            Event::BlockStarted {
                step,
                block,
                kind,
                index,
                item,
            } => Emitted::WorkflowBlockStarted(WorkflowBlockStarted {
                run,
                step,
                block: name(block),
                kind: kind.into(),
                index: index.map(u16::from),
                item,
            }),
            Event::Stepped {
                step,
                block,
                outcome,
                item,
                delta,
            } => Emitted::WorkflowStepped(WorkflowStepped {
                run,
                step,
                block: name(block),
                outcome: from_outcome(outcome),
                item: item.map(u16::from),
                delta: sdk::wire::encode_bytes(&delta),
            }),
            Event::RunEnded { reason } => Emitted::WorkflowRunEnded(WorkflowRunEnded {
                run,
                reason: reason.into(),
                gaps,
            }),
        })
        .collect();
    assert!(batch.len() <= transit::EVENTS_MAX);
    batch
}

/// Whether a refusal is the emit budget's, the one emit refusal a run outlives. Input: the
/// refusal. Output: the answer.
fn budget_refused(refusal: &Refusal) -> bool {
    matches!(refusal, Refusal::Failed { code } if code == EMIT_BUDGET)
}

/// Starts a run of a named workflow for a project: checks the project and the live-run
/// count, loads the graph, merges the input, puts the head and announces the first block,
/// all or nothing. No event carries the input, so it is bounded by the run state, not by
/// the checkpoint delta. Inputs: the host bound to the workflow plugin, the project, the
/// workflow name and the encoded input delta. Output: the run id, or
/// `workflow_head_bounds`, `workflow_runs_full`, `workflow_unknown`, a codec or merge
/// refusal, or the bus refusal, the emit budget's included.
pub fn start(
    host: &dyn sdk::Host,
    project: String,
    workflow: String,
    input: Vec<u8>,
) -> Result<u64, Refusal> {
    if project.is_empty() || project.len() > PROJECT_BYTES_MAX {
        return Err(rejected("workflow_head_bounds"));
    }
    let count = read_counter(host, COUNT_KEY)?;
    assert!(count <= RUNS_LIVE_MAX);
    if count == RUNS_LIVE_MAX {
        return Err(rejected("workflow_runs_full"));
    }
    let Some(loaded) = load(host, &workflow)? else {
        return Err(rejected("workflow_unknown"));
    };
    let delta = decode_within(&loaded.graph, &input, STATE_BYTES_MAX).map_err(rejected)?;
    let (head, events) =
        transit::start(&loaded.graph, loaded.hash, project.clone(), &delta).map_err(rejected)?;
    let run = read_counter(host, NEXT_KEY)?.max(1);
    let next = run
        .checked_add(1)
        .ok_or_else(|| failed("workflow_run_ids"))?;
    write_counter(host, NEXT_KEY, next)?;
    if let Some(head) = &head {
        ask::question(host, &loaded.graph, run, head)?;
        storage::put(host, run_key(run), encode_head(head).map_err(rejected)?)?;
        write_counter(host, COUNT_KEY, count + 1)?;
    }
    workflow::emit_batch(host, &emitted(&loaded.graph, run, &project, 0, events))?;
    Ok(run)
}

/// Finishes a block of a run and steps it on, in the calling request's transaction: a
/// finish an older announce explains is `stale` and changes nothing, a run whose graph
/// changed is paused once and answered `stale`, and an emit the budget refuses still
/// commits the head, counting the dropped checkpoint and keeping what the run owes for
/// the resume tick. A finish naming a step other than the one the run stands at is an
/// older announce's and is `stale` too. Inputs: the host bound to the workflow plugin, the
/// run, the step the block was announced at, the block name, the fan-out item, the
/// outcome, the encoded output and who finishes. Output: accepted or
/// stale, or `workflow_block_unknown`, `workflow_ask_owner_caller`, a codec, answer or
/// merge refusal, `workflow_item_too_large`, or the bus refusal.
#[allow(clippy::too_many_arguments)]
pub fn block_done(
    host: &dyn sdk::Host,
    run: u64,
    step: u32,
    block: String,
    item: Option<u16>,
    outcome: Outcome,
    output: Vec<u8>,
    caller: Caller,
) -> Result<BlockDone, Refusal> {
    finish_block(host, run, step, block, item, outcome, output, caller, None)
}

/// [`block_done`] for a failed block that says why, in a code: a run it stops is listed
/// under that code. Inputs: those of [`block_done`] without the outcome, then the code.
/// Output: that of [`block_done`].
#[allow(clippy::too_many_arguments)]
pub fn block_failed(
    host: &dyn sdk::Host,
    run: u64,
    step: u32,
    block: String,
    item: Option<u16>,
    output: Vec<u8>,
    caller: Caller,
    code: &str,
) -> Result<BlockDone, Refusal> {
    let outcome = Outcome::Failed;
    finish_block(
        host,
        run,
        step,
        block,
        item,
        outcome,
        output,
        caller,
        Some(code),
    )
}

#[allow(clippy::too_many_arguments)]
fn finish_block(
    host: &dyn sdk::Host,
    run: u64,
    step: u32,
    block: String,
    item: Option<u16>,
    outcome: Outcome,
    output: Vec<u8>,
    caller: Caller,
    code: Option<&str>,
) -> Result<BlockDone, Refusal> {
    let Ok(item) = item.map(u8::try_from).transpose() else {
        return Err(rejected(UNKNOWN));
    };
    let key = run_key(run);
    let Some(bytes) = storage::get(host, key.clone())? else {
        return Ok(BlockDone::Stale);
    };
    let identity = head_identity(&bytes).map_err(failed)?;
    let loaded = load(host, &identity.workflow)?;
    let Some(loaded) = loaded.filter(|loaded| loaded.hash == identity.graph_hash) else {
        if identity.paused.is_none() {
            let paused = pause_encoded(&bytes, GRAPH_CHANGED).map_err(failed)?;
            storage::put(host, key, paused)?;
            recovery::remember_changed(host, run, &identity.project, &identity.workflow)?;
        }
        return Ok(BlockDone::Stale);
    };
    let graph = &loaded.graph;
    let head = decode_head(graph, &bytes).map_err(failed)?;
    if head.paused.is_some() {
        return Ok(BlockDone::Stale);
    }
    let Some(index) = block_index(graph, &block) else {
        return Err(rejected(UNKNOWN));
    };
    let finished = transit::finish(
        graph,
        &head,
        step,
        index,
        item,
        to_outcome(outcome),
        &output,
        caller,
    );
    let (mut next, mut events) = match finished {
        Ok(stepped) => stepped,
        Err(NOT_LIVE) => return Ok(BlockDone::Stale),
        Err(code) => return Err(rejected(code)),
    };
    ask::raise(host, graph, run, &mut next, &mut events)?;
    commit(host, run, graph, &head, next, events, code)?;
    Ok(BlockDone::Accepted)
}

/// Commits a step: emits its batch, then puts the new head or, for an ended run, removes
/// it and frees its slot. A batch the emit budget refuses is dropped: the head still
/// commits, its checkpoints count as gaps and it keeps what it owes, the announces of its
/// new blocks or its end, for the resume tick. Inputs: the host, the run, the graph, the
/// head before the step, the head after it (none when the run ended) and the step's
/// events. Output: Ok, or a refusal other than the budget's.
fn commit(
    host: &dyn sdk::Host,
    run: u64,
    graph: &Graph,
    before: &Head,
    next: Option<Head>,
    events: Vec<Event>,
    code: Option<&str>,
) -> Result<(), Refusal> {
    let (next, events) = recovery::hold_failed(host, run, graph, before, next, events, code)?;
    let checkpoints = events
        .iter()
        .filter(|event| matches!(event, Event::Stepped { .. }))
        .count();
    let announced = events
        .iter()
        .any(|event| matches!(event, Event::BlockStarted { .. }));
    let reason = events.iter().find_map(|event| match event {
        Event::RunEnded { reason } => {
            Some(EndReason::of_code(reason).expect("transit ends a run with a known reason"))
        }
        _ => None,
    });
    let batch = emitted(graph, run, &before.project, before.gaps, events);
    let sent = match workflow::emit_batch(host, &batch) {
        Ok(()) => true,
        Err(refusal) if budget_refused(&refusal) => false,
        Err(refusal) => return Err(refusal),
    };
    let gaps = |head: &Head| -> u32 {
        let dropped = if sent { 0 } else { checkpoints };
        head.gaps
            .saturating_add(u32::try_from(dropped).expect("one step drops few checkpoints"))
    };
    match next {
        Some(mut head) => {
            head.gaps = gaps(before);
            if announced {
                head.pending = (!sent).then_some(Pending::Announce);
            }
            storage::put(host, run_key(run), encode_head(&head).map_err(rejected)?)
        }
        None if sent => end(host, run),
        None => {
            let reason = reason.expect("a step that ends a run emits its end");
            let mut head = before.clone();
            head.gaps = gaps(before);
            head.live = None;
            head.join = None;
            head.pending = Some(Pending::End(reason));
            storage::put(host, run_key(run), encode_head(&head).map_err(rejected)?)
        }
    }
}

/// Removes an ended run's head and frees its slot. Inputs: the host and the run. Output:
/// Ok, or the bus refusal.
pub(crate) fn end(host: &dyn sdk::Host, run: u64) -> Result<(), Refusal> {
    let removed = storage::remove(host, run_key(run))?;
    assert!(removed, "an ended run had a head");
    let count = read_counter(host, COUNT_KEY)?;
    assert!((1..=RUNS_LIVE_MAX).contains(&count));
    write_counter(host, COUNT_KEY, count - 1)
}

/// Sends what each pending run owes: its announces rebuilt from the head, or its end.
/// A run paused for a changed graph, or whose graph changed, is skipped and not counted.
/// Input: the host bound to the workflow plugin. Output: how many runs still owe events,
/// or a refusal other than the emit budget's.
pub fn resume(host: &dyn sdk::Host) -> Result<u32, Refusal> {
    let mut still: u32 = 0;
    let mut after: Option<String> = None;
    for _ in 0..KEY_PAGES_MAX {
        let page = storage::keys(host, after.clone())?;
        for key in &page.keys {
            let Some(run) = key_run(key) else {
                continue;
            };
            if !resume_one(host, run)? {
                still += 1;
            }
        }
        if !page.more {
            return Ok(still);
        }
        after = page.keys.last().cloned();
    }
    Err(failed("workflow_resume_pages"))
}

/// Sends what one run owes: a delayed end first, from the header alone whatever its graph
/// or pause; announces only for an unpaused run whose graph is unchanged. Inputs: the host
/// and the run. Output: false when the run still owes events after the call, true
/// otherwise, or a refusal other than the budget's.
fn resume_one(host: &dyn sdk::Host, run: u64) -> Result<bool, Refusal> {
    let Some(bytes) = storage::get(host, run_key(run))? else {
        return Ok(true);
    };
    let identity = head_identity(&bytes).map_err(failed)?;
    if let Some(Pending::End(reason)) = identity.pending {
        return end_owed(host, run, reason, identity.gaps);
    }
    if identity.paused.is_some() {
        return Ok(true);
    }
    let Some(loaded) = load(host, &identity.workflow)? else {
        return Ok(true);
    };
    if loaded.hash != identity.graph_hash {
        return Ok(true);
    }
    let mut head = decode_head(&loaded.graph, &bytes).map_err(failed)?;
    assert_eq!(head.pending, identity.pending);
    if head.pending != Some(Pending::Announce) {
        return Ok(true);
    }
    let events = transit::announces(&loaded.graph, &head).map_err(failed)?;
    let batch = emitted(&loaded.graph, run, &head.project, head.gaps, events);
    match workflow::emit_batch(host, &batch) {
        Ok(()) => {}
        Err(refusal) if budget_refused(&refusal) => return Ok(false),
        Err(refusal) => return Err(refusal),
    }
    head.pending = None;
    storage::put(host, run_key(run), encode_head(&head).map_err(rejected)?)?;
    Ok(true)
}

/// Sends the end a run owes from its header alone, whatever its graph or pause, then
/// removes its head and frees its slot. Inputs: the host, the run, the end reason and its
/// gaps. Output: false when the emit budget refused the end and the run still owes it,
/// true once it ended, or another refusal.
fn end_owed(host: &dyn sdk::Host, run: u64, reason: EndReason, gaps: u32) -> Result<bool, Refusal> {
    let ended = Emitted::WorkflowRunEnded(WorkflowRunEnded {
        run,
        reason: reason.code().into(),
        gaps,
    });
    match workflow::emit_batch(host, &[ended]) {
        Ok(()) => {}
        Err(refusal) if budget_refused(&refusal) => return Ok(false),
        Err(refusal) => return Err(refusal),
    }
    end(host, run)?;
    Ok(true)
}

/// Reads one run as the owner sees it. A run whose graph is gone or changed is read from
/// its header alone: no block, no state, paused for the changed graph, its gaps kept.
/// Inputs: the host bound to the workflow plugin and the run. Output: the view,
/// `workflow_run_unknown`, a codec refusal, or the bus refusal.
pub fn status(host: &dyn sdk::Host, run: u64) -> Result<RunView, Refusal> {
    let Some(bytes) = storage::get(host, run_key(run))? else {
        return Err(rejected("workflow_run_unknown"));
    };
    let identity = head_identity(&bytes).map_err(failed)?;
    let loaded = load(host, &identity.workflow)?;
    let Some(loaded) = loaded.filter(|loaded| loaded.hash == identity.graph_hash) else {
        return Ok(RunView {
            run,
            project: identity.project,
            workflow: identity.workflow,
            block: None,
            step: identity.step,
            state: Vec::new(),
            paused: Some(
                identity
                    .paused
                    .unwrap_or_else(|| String::from(GRAPH_CHANGED)),
            ),
            gaps: identity.gaps,
        });
    };
    let head = decode_head(&loaded.graph, &bytes).map_err(failed)?;
    let block = head
        .live
        .map(|live| loaded.graph.blocks[usize::from(live)].name.clone());
    Ok(RunView {
        run,
        project: head.project,
        workflow: head.workflow,
        block,
        step: head.step,
        state: encode_state(&head.state),
        paused: head.paused,
        gaps: head.gaps,
    })
}

/// Lists one page of live runs in id order, each with its gaps, read from the header
/// alone. Inputs: the host bound to the workflow plugin, the run the page starts after
/// (none for the first page) and the page size, 1 to [`RUNS_PAGE_MAX`]. Output: the page,
/// `workflow_page_limit` for another size, a codec refusal, or the bus refusal.
pub fn runs(host: &dyn sdk::Host, after: Option<u64>, limit: u16) -> Result<RunPage, Refusal> {
    if !(1..=RUNS_PAGE_MAX).contains(&limit) {
        return Err(rejected("workflow_page_limit"));
    }
    let mut items: Vec<RunItem> = Vec::new();
    let mut cursor = Some(after.map_or_else(|| String::from(RUN_PREFIX), run_key));
    for _ in 0..KEY_PAGES_MAX {
        let page = storage::keys(host, cursor.clone())?;
        for key in &page.keys {
            let Some(run) = key_run(key) else {
                continue;
            };
            if items.len() == usize::from(limit) {
                return Ok(RunPage {
                    runs: items,
                    more: true,
                });
            }
            let Some(bytes) = storage::get(host, key.clone())? else {
                continue;
            };
            let identity = head_identity(&bytes).map_err(failed)?;
            items.push(RunItem {
                run,
                gaps: identity.gaps,
            });
        }
        if !page.more {
            return Ok(RunPage {
                runs: items,
                more: false,
            });
        }
        cursor = page.keys.last().cloned();
    }
    Err(failed("workflow_runs_pages"))
}

/// The workflow plugin's server for the `workflow` stem. The gateway admits `start`,
/// `cancel` and `retry` only with the owner's confirmation.
pub struct Workflow;

/// The served provider the engine's generated `served()` names for the `workflow` stem.
pub static WORKFLOW: Workflow = Workflow;

impl workflow::Serve for Workflow {
    fn start(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        workflow: String,
        input: Vec<u8>,
    ) -> Result<u64, Refusal> {
        start(host, project, workflow, input)
    }

    fn status(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        run: u64,
    ) -> Result<RunView, Refusal> {
        status(host, run)
    }

    fn runs(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        after: Option<u64>,
        limit: u16,
    ) -> Result<RunPage, Refusal> {
        runs(host, after, limit)
    }

    fn block_done(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        run: u64,
        step: u32,
        block: String,
        item: Option<u16>,
        outcome: Outcome,
        output: Vec<u8>,
    ) -> Result<BlockDone, Refusal> {
        block_done(
            host,
            run,
            step,
            block,
            item,
            outcome,
            output,
            Caller::Plugin,
        )
    }

    fn cancel(&self, host: &dyn sdk::Host, _caller: &'static str, run: u64) -> Result<(), Refusal> {
        cancel(host, run)
    }

    fn resume(&self, host: &dyn sdk::Host, _caller: &'static str) -> Result<u32, Refusal> {
        resume(host)
    }

    fn recovery(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
    ) -> Result<RecoveryBanner, Refusal> {
        recovery_banner(host, &project)
    }

    fn retry(&self, host: &dyn sdk::Host, _caller: &'static str, run: u64) -> Result<(), Refusal> {
        recovery_retry(host, run)
    }

    fn dismiss(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        run: u64,
    ) -> Result<(), Refusal> {
        recovery_dismiss(host, run)
    }
}
