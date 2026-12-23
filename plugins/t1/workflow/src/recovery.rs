//! Recovery of stopped runs: the record the banner reads, and the owner's retry and
//! dismiss. A run whose last block failed is kept, paused, instead of ended.

use crate::codec::{Reader, put_text};
use crate::graph::Graph;
use crate::head::{
    EndReason, HEAD_WORKFLOW_BYTES_MAX, Head, PAUSED_BYTES_MAX, PROJECT_BYTES_MAX, decode_head,
    encode_head, head_identity,
};
use crate::serve::{GRAPH_CHANGED, emitted, end, failed, load, rejected, run_key};
use crate::transit::{Event, Outcome, announces};
use crate::{NAME_BYTES_MAX, VALUE_BYTES_MAX};
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::storage;
use sdk::generated::workflow::{self, Emitted, RecoveryBanner, RecoveryItem, WorkflowRunEnded};

/// Why a run whose last block failed is paused; such a run can be retried.
pub const RUN_FAILED: &str = "workflow_run_failed";

/// The reason a dismissed run ends with.
pub const DISMISSED: &str = "workflow_dismissed";

/// The most runs the recovery record holds. A run that fails while it is full ends.
pub const RECOVERY_MAX: usize = sdk::LIST_ITEMS_MAX;

/// The record listing the stopped runs, read whole by one `storage.get`.
const RECORD_KEY: &str = "recovery";

/// The most bytes of one encoded entry: the id and four length-prefixed texts.
const ENTRY_BYTES_MAX: usize =
    8 + 4 * 4 + PROJECT_BYTES_MAX + HEAD_WORKFLOW_BYTES_MAX + NAME_BYTES_MAX + PAUSED_BYTES_MAX;

const _: () = assert!(RECOVERY_MAX * ENTRY_BYTES_MAX <= VALUE_BYTES_MAX);

/// Reads the record. Input: the host. Output: its entries, oldest first.
fn read(host: &dyn sdk::Host) -> Result<Vec<RecoveryItem>, Refusal> {
    let Some(bytes) = storage::get(host, RECORD_KEY.into())? else {
        return Ok(Vec::new());
    };
    let mut reader = Reader::new(&bytes);
    let count = usize::from(reader.u8().map_err(failed)?);
    if count > RECOVERY_MAX {
        return Err(failed("workflow_codec_bounds"));
    }
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let run = u64::from_le_bytes(reader.array().map_err(failed)?);
        let project = reader.text(PROJECT_BYTES_MAX).map_err(failed)?;
        let workflow = reader.text(HEAD_WORKFLOW_BYTES_MAX).map_err(failed)?;
        let block = reader.text(NAME_BYTES_MAX).map_err(failed)?;
        let reason = reader.text(PAUSED_BYTES_MAX).map_err(failed)?;
        let retry = reason == RUN_FAILED;
        items.push(RecoveryItem {
            run,
            project,
            workflow,
            block,
            reason,
            retry,
        });
    }
    reader.finish().map_err(failed)?;
    Ok(items)
}

/// Writes the record. Inputs: the host and at most [`RECOVERY_MAX`] entries. Output: Ok,
/// or the bus refusal.
fn write(host: &dyn sdk::Host, items: &[RecoveryItem]) -> Result<(), Refusal> {
    assert!(items.len() <= RECOVERY_MAX);
    let mut out = Vec::new();
    out.push(u8::try_from(items.len()).expect("the record is bounded"));
    for item in items {
        out.extend_from_slice(&item.run.to_le_bytes());
        for text in [&item.project, &item.workflow, &item.block, &item.reason] {
            put_text(&mut out, text);
        }
    }
    storage::put(host, RECORD_KEY.into(), out)
}

/// Adds a stopped run. Inputs: the host, the run, its project, workflow, block and pause
/// reason. Output: false when the record is full, or the bus refusal.
fn remember(
    host: &dyn sdk::Host,
    run: u64,
    project: &str,
    workflow: &str,
    block: &str,
    reason: &str,
) -> Result<bool, Refusal> {
    let mut items = read(host)?;
    items.retain(|item| item.run != run);
    if items.len() == RECOVERY_MAX {
        return Ok(false);
    }
    items.push(RecoveryItem {
        run,
        project: project.into(),
        workflow: workflow.into(),
        block: block.into(),
        reason: reason.into(),
        retry: reason == RUN_FAILED,
    });
    write(host, &items)?;
    Ok(true)
}

/// Lists a run paused because its graph changed; it can only be dismissed. Inputs: the
/// host, the run, its project and workflow. Output: Ok, or the bus refusal.
pub(crate) fn remember_changed(
    host: &dyn sdk::Host,
    run: u64,
    project: &str,
    workflow: &str,
) -> Result<(), Refusal> {
    remember(host, run, project, workflow, "", GRAPH_CHANGED).map(|_| ())
}

/// Keeps a run that a failed or refused block would end: the head stays as it stood,
/// paused, and the end event is dropped. A step limit ends the run, since a retry would
/// meet it again. Inputs: the host, the run, its graph, the head before the step, the head
/// after it and the step's events. Output: the head to commit and the events to emit.
pub(crate) fn hold_failed(
    host: &dyn sdk::Host,
    run: u64,
    graph: &Graph,
    before: &Head,
    next: Option<Head>,
    mut events: Vec<Event>,
) -> Result<(Option<Head>, Vec<Event>), Refusal> {
    let block = events.iter().find_map(|event| match event {
        Event::Stepped { block, outcome, .. } if *outcome != Outcome::Done => Some(*block),
        _ => None,
    });
    let ends = events.iter().any(|event| {
        matches!(event, Event::RunEnded { reason }
            if EndReason::of_code(reason) != Some(EndReason::StepLimit))
    });
    let (Some(block), true) = (block, ends) else {
        return Ok((next, events));
    };
    let name = &graph.blocks[usize::from(block)].name;
    if !remember(
        host,
        run,
        &before.project,
        &before.workflow,
        name,
        RUN_FAILED,
    )? {
        return Ok((next, events));
    }
    events.retain(|event| !matches!(event, Event::RunEnded { .. }));
    let mut held = before.clone();
    held.paused = Some(RUN_FAILED.into());
    Ok((Some(held), events))
}

/// The stopped runs of a project, oldest first, from one record read. Inputs: the host and
/// the project. Output: the banner, or the bus refusal.
pub fn recovery_banner(host: &dyn sdk::Host, project: &str) -> Result<RecoveryBanner, Refusal> {
    let mut runs = read(host)?;
    runs.retain(|item| item.project == project);
    Ok(RecoveryBanner { runs })
}

/// Announces a failed run's block again at a new step, so a late finish of the old one is
/// stale, and takes it off the banner, all or nothing. Inputs: the host and the run.
/// Output: Ok, or `workflow_run_unknown`, `workflow_recovery_not_retryable`,
/// `workflow_graph_changed`, or the bus refusal.
pub fn recovery_retry(host: &dyn sdk::Host, run: u64) -> Result<(), Refusal> {
    let mut items = read(host)?;
    let Some(at) = items.iter().position(|item| item.run == run) else {
        return Err(rejected("workflow_run_unknown"));
    };
    if !items[at].retry {
        return Err(rejected("workflow_recovery_not_retryable"));
    }
    let key = run_key(run);
    let Some(bytes) = storage::get(host, key.clone())? else {
        return Err(rejected("workflow_run_unknown"));
    };
    let identity = head_identity(&bytes).map_err(failed)?;
    let loaded = load(host, &identity.workflow)?;
    let Some(loaded) = loaded.filter(|loaded| loaded.hash == identity.graph_hash) else {
        return Err(rejected(GRAPH_CHANGED));
    };
    let mut head = decode_head(&loaded.graph, &bytes).map_err(failed)?;
    head.paused = None;
    head.step = head
        .step
        .checked_add(1)
        .ok_or_else(|| failed("workflow_codec_bounds"))?;
    let events = announces(&loaded.graph, &head).map_err(failed)?;
    let batch = emitted(&loaded.graph, run, &head.project, head.gaps, events);
    workflow::emit_batch(host, &batch)?;
    storage::put(host, key, encode_head(&head).map_err(rejected)?)?;
    items.remove(at);
    write(host, &items)
}

/// Ends a stopped run and takes it off the banner, all or nothing. Inputs: the host and the
/// run. Output: Ok, or `workflow_run_unknown` for a run the banner does not list, or the
/// bus refusal.
pub fn recovery_dismiss(host: &dyn sdk::Host, run: u64) -> Result<(), Refusal> {
    let mut items = read(host)?;
    let Some(at) = items.iter().position(|item| item.run == run) else {
        return Err(rejected("workflow_run_unknown"));
    };
    if let Some(bytes) = storage::get(host, run_key(run))? {
        let gaps = head_identity(&bytes).map_err(failed)?.gaps;
        workflow::emit_batch(
            host,
            &[Emitted::WorkflowRunEnded(WorkflowRunEnded {
                run,
                reason: DISMISSED.into(),
                gaps,
            })],
        )?;
        end(host, run)?;
    }
    items.remove(at);
    write(host, &items)
}
