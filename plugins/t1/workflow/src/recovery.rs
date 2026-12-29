//! Recovery of stopped runs: the record the banner reads, and the owner's retry and
//! dismiss. A run whose last block failed is kept, paused, instead of ended.

use crate::ask;
use crate::codec::{Reader, decode_delta, put_text};
use crate::graph::{BlockKind, Graph};
use crate::head::{
    EndReason, HEAD_WORKFLOW_BYTES_MAX, Head, PAUSED_BYTES_MAX, PROJECT_BYTES_MAX, decode_head,
    encode_head, head_identity,
};
use crate::serve::RUNS_LIVE_MAX;
use crate::serve::{
    GRAPH_CHANGED, KEY_PAGES_MAX, emitted, end, failed, key_run, load, rejected, run_key,
};
use crate::state::merge;
use crate::transit::{Event, Outcome, announces};
use crate::{NAME_BYTES_MAX, VALUE_BYTES_MAX};
use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::storage;
use sdk::generated::workflow::{self, Emitted, RecoveryBanner, RecoveryItem, WorkflowRunEnded};

/// Why a run whose last block failed is paused, and the reason listed for one whose failure
/// named no code; such a run can be retried.
pub const RUN_FAILED: &str = "workflow_run_failed";

/// The reason a dismissed run ends with.
pub const DISMISSED: &str = "workflow_dismissed";

/// The reason a run the owner cancelled ends with.
pub const CANCELLED: &str = "workflow_cancelled";

/// The most runs the recovery record holds. A run that fails while it is full ends.
pub const RECOVERY_MAX: usize = sdk::LIST_ITEMS_MAX;

/// The record listing the stopped runs, read whole by one `storage.get`.
const RECORD_KEY: &str = "recovery";

/// The record of what failed runs have tried, per run: the fan-out items that failed and
/// the block a retry sent out again.
const TRIES_KEY: &str = "recovery/tries";

/// The record of the code each run's latest failed step gave, per run.
const CODES_KEY: &str = "recovery/codes";

/// The most bytes of one codes entry: the run and the length-prefixed code.
const CODE_BYTES_MAX: usize = 8 + 4 + PAUSED_BYTES_MAX;

/// The bytes of one tries entry: the run, the item mask and the block.
const TRY_BYTES: usize = 8 + 8 + 1;

/// The block index of a run no retry is out for.
const NO_BLOCK: u8 = u8::MAX;

const _: () = assert!(RUNS_LIVE_MAX as usize * TRY_BYTES <= VALUE_BYTES_MAX);
const _: () = assert!(RUNS_LIVE_MAX as usize * CODE_BYTES_MAX <= VALUE_BYTES_MAX);

/// What one run has tried: a bit per failed item of its current fan-out, and the block a
/// retry sent out again, [`NO_BLOCK`] for none.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Tried {
    failed: u64,
    retried: u8,
}

impl Tried {
    const NONE: Self = Self {
        failed: 0,
        retried: NO_BLOCK,
    };
}

/// Reads the tries record. Input: the host. Output: its entries.
fn tries(host: &dyn sdk::Host) -> Result<Vec<(u64, Tried)>, Refusal> {
    let bytes = storage::get(host, TRIES_KEY.into())?.unwrap_or_default();
    let mut reader = Reader::new(&bytes);
    let count = bytes.len() / TRY_BYTES;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let run = u64::from_le_bytes(reader.array().map_err(failed)?);
        let mask = u64::from_le_bytes(reader.array().map_err(failed)?);
        let retried = reader.u8().map_err(failed)?;
        entries.push((
            run,
            Tried {
                failed: mask,
                retried,
            },
        ));
    }
    reader.finish().map_err(failed)?;
    Ok(entries)
}

/// What a run has tried. Inputs: the host and the run. Output: it, none tried for a run
/// the record does not hold.
fn tried(host: &dyn sdk::Host, run: u64) -> Result<Tried, Refusal> {
    Ok(tries(host)?
        .into_iter()
        .find(|(known, _)| *known == run)
        .map_or(Tried::NONE, |(_, tried)| tried))
}

/// Whether a text is a code a record may hold: lowercase letters, digits and underscores,
/// never a message.
fn is_code(text: &str) -> bool {
    let strange =
        text.trim_start_matches(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    matches!((text.len(), strange), (1..=PAUSED_BYTES_MAX, ""))
}

/// Reads the codes record. Input: the host. Output: its entries.
fn codes(host: &dyn sdk::Host) -> Result<Vec<(u64, String)>, Refusal> {
    let Some(bytes) = storage::get(host, CODES_KEY.into())? else {
        return Ok(Vec::new());
    };
    let mut reader = Reader::new(&bytes);
    let count = usize::from(reader.u8().map_err(failed)?);
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let run = u64::from_le_bytes(reader.array().map_err(failed)?);
        entries.push((run, reader.text(PAUSED_BYTES_MAX).map_err(failed)?));
    }
    reader.finish().map_err(failed)?;
    Ok(entries)
}

/// Sets or drops the code of a run's failed step, writing only on a change. Inputs: the
/// host, the run and the code. Output: Ok, or the bus refusal.
fn keep_code(host: &dyn sdk::Host, run: u64, code: Option<&str>) -> Result<(), Refusal> {
    let mut entries = codes(host)?;
    let held = entries.iter().position(|(known, _)| *known == run);
    if held.map(|at| entries[at].1.as_str()) == code {
        return Ok(());
    }
    if let Some(at) = held {
        entries.remove(at);
    }
    if let Some(code) = code {
        entries.push((run, code.into()));
    }
    let mut out = Vec::new();
    out.push(u8::try_from(entries.len()).expect("one entry per live run"));
    for (run, code) in &entries {
        out.extend_from_slice(&run.to_le_bytes());
        put_text(&mut out, code);
    }
    storage::put(host, CODES_KEY.into(), out)
}

/// Sets what a run has tried, dropping its entry when nothing is, and writes only on a
/// change. Inputs: the host, the run and the value. Output: Ok, or the bus refusal.
fn keep_tried(host: &dyn sdk::Host, run: u64, value: Tried) -> Result<(), Refusal> {
    if value == Tried::NONE {
        keep_code(host, run, None)?;
    }
    let mut entries = tries(host)?;
    let at = entries.iter().position(|(known, _)| *known == run);
    match (at, value == Tried::NONE) {
        (None, true) => return Ok(()),
        (Some(at), true) => {
            entries.remove(at);
        }
        (Some(at), false) if entries[at].1 == value => return Ok(()),
        (Some(at), false) => entries[at].1 = value,
        (None, false) => entries.push((run, value)),
    }
    assert!(entries.len() <= RUNS_LIVE_MAX as usize);
    let mut out = Vec::with_capacity(entries.len() * TRY_BYTES);
    for (run, tried) in entries {
        out.extend_from_slice(&run.to_le_bytes());
        out.extend_from_slice(&tried.failed.to_le_bytes());
        out.push(tried.retried);
    }
    storage::put(host, TRIES_KEY.into(), out)
}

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
        let retry = reason != GRAPH_CHANGED;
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
        retry: reason != GRAPH_CHANGED,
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

/// Keeps a run that would end after a failed or refused block: the head stays as it
/// stood, paused, with every failed fan-out item left to run, and the end event is dropped.
/// A block that already had its one retry is listed to be dismissed only. The run ends
/// instead when the step limit ends it, since a retry would meet it again, or when the banner
/// is full. An `ask_owner` block
/// the owner dismissed is no failure. Inputs: the host, the run, its graph, the head before
/// the step, the head after it, the step's events and the code a failed block gave. The run
/// is listed under that code, or under the latest one an item of its fan-out gave. Output:
/// the head to commit and the events to emit.
pub(crate) fn hold_failed(
    host: &dyn sdk::Host,
    run: u64,
    graph: &Graph,
    before: &Head,
    next: Option<Head>,
    mut events: Vec<Event>,
    code: Option<&str>,
) -> Result<(Option<Head>, Vec<Event>), Refusal> {
    let finished = events.iter().find_map(|event| match event {
        Event::Stepped {
            block,
            outcome,
            item,
            delta,
            ..
        } => Some((*block, *outcome != Outcome::Done, *item, delta.clone())),
        _ => None,
    });
    let Some((block, failure, item, delta)) = finished else {
        return Ok((next, events));
    };
    let asks = matches!(
        graph.blocks[usize::from(block)].kind,
        BlockKind::AskOwner { .. }
    );
    let bit = match item {
        Some(at) if failure => 1_u64 << at,
        _ => 0,
    };
    let reason = events.iter().find_map(|event| match event {
        Event::RunEnded { reason } => EndReason::of_code(reason),
        _ => None,
    });
    let code = code.filter(|code| failure && is_code(code));
    let mut tried = tried(host, run)?;
    let Some(reason) = reason else {
        let advanced = events
            .iter()
            .any(|event| matches!(event, Event::BlockStarted { .. }));
        if advanced {
            tried = Tried::NONE;
        } else {
            tried.failed |= bit;
        }
        keep_tried(host, run, tried)?;
        if !advanced && code.is_some() {
            keep_code(host, run, code)?;
        }
        return Ok((next, events));
    };
    let mask = tried.failed | bit;
    let spent = tried.retried == block;
    let hold = (failure || mask != 0) && !asks && reason != EndReason::StepLimit;
    let name = &graph.blocks[usize::from(block)].name;
    let listed = match code {
        Some(code) => Some(code.into()),
        None => codes(host)?
            .into_iter()
            .find(|(known, _)| *known == run)
            .map(|(_, code)| code),
    };
    if !hold
        || !remember(
            host,
            run,
            &before.project,
            &before.workflow,
            name,
            listed.as_deref().unwrap_or(RUN_FAILED),
        )?
    {
        keep_tried(host, run, Tried::NONE)?;
        return Ok((next, events));
    }
    let kept = if spent {
        Tried {
            failed: 0,
            retried: block,
        }
    } else {
        Tried::NONE
    };
    keep_tried(host, run, kept)?;
    events.retain(|event| !matches!(event, Event::RunEnded { .. }));
    let mut held = before.clone();
    held.paused = Some(RUN_FAILED.into());
    if let Some(join) = held.join.as_mut() {
        if let (Some(at), false) = (item, failure) {
            join.done |= 1 << at;
            let delta = decode_delta(graph, &delta).map_err(failed)?;
            merge(graph, &mut held.state, &delta).map_err(failed)?;
        }
        join.done &= !mask;
    }
    Ok((Some(held), events))
}

/// Whether a listed run stopped at a block that already had its one retry. Inputs: the host
/// and the run. Output: the answer, or the bus refusal.
fn spent(host: &dyn sdk::Host, run: u64) -> Result<bool, Refusal> {
    Ok(tried(host, run)?.retried != NO_BLOCK)
}

/// The stopped runs of a project, oldest first, from one record read. Inputs: the host and
/// the project. Output: the banner, or the bus refusal.
pub fn recovery_banner(host: &dyn sdk::Host, project: &str) -> Result<RecoveryBanner, Refusal> {
    let mut runs = read(host)?;
    runs.retain(|item| item.project == project);
    for item in &mut runs {
        item.retry &= !spent(host, item.run)?;
    }
    Ok(RecoveryBanner { runs })
}

/// Announces a failed run's block again at a new step, once, so a late finish of the old
/// one is stale, and takes it off the banner, all or nothing. Inputs: the host and the run.
/// Output: Ok, or `workflow_run_unknown`, `workflow_recovery_not_retryable`,
/// `workflow_graph_changed`, or the bus refusal.
pub fn recovery_retry(host: &dyn sdk::Host, run: u64) -> Result<(), Refusal> {
    let mut items = read(host)?;
    let Some(at) = items.iter().position(|item| item.run == run) else {
        return Err(rejected("workflow_run_unknown"));
    };
    if !items[at].retry || spent(host, run)? {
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
    if let Some(live) = head.live {
        let retried = match (head.join, &loaded.graph.blocks[usize::from(live)].kind) {
            (Some(_), BlockKind::FanOut { block, .. }) => *block,
            _ => live,
        };
        keep_tried(host, run, Tried { failed: 0, retried })?;
    }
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
        close(host, run, &bytes, DISMISSED)?;
    }
    keep_tried(host, run, Tried::NONE)?;
    items.remove(at);
    write(host, &items)
}

/// Stops a run: ends it, takes back its open question and takes it off the banner, all or
/// nothing. The run ends first, so taking the question back delivers nothing to it. A run whose graph changed keeps any question, which it can no longer name.
/// Inputs: the host and the run. Output: Ok, `workflow_run_unknown`, or the bus refusal.
pub fn cancel(host: &dyn sdk::Host, run: u64) -> Result<(), Refusal> {
    let Some(bytes) = storage::get(host, run_key(run))? else {
        return Err(rejected("workflow_run_unknown"));
    };
    let identity = head_identity(&bytes).map_err(failed)?;
    let loaded = load(host, &identity.workflow)?;
    close(host, run, &bytes, CANCELLED)?;
    if let Some(loaded) = loaded.filter(|loaded| loaded.hash == identity.graph_hash) {
        let head = decode_head(&loaded.graph, &bytes).map_err(failed)?;
        if head.paused.is_none() {
            ask::withdraw(host, &loaded.graph, run, &head)?;
        }
    }
    keep_tried(host, run, Tried::NONE)?;
    let mut items = read(host)?;
    let held = items.len();
    items.retain(|item| item.run != run);
    if items.len() == held {
        return Ok(());
    }
    write(host, &items)
}

/// The runs whose head names a project. A head that cannot be read names none. Inputs: the
/// host and the project. Output: the runs, or the bus refusal.
fn runs_of(host: &dyn sdk::Host, project: &str) -> Result<Vec<u64>, Refusal> {
    let mut runs = Vec::new();
    let mut after: Option<String> = None;
    for _ in 0..KEY_PAGES_MAX {
        let page = storage::keys(host, after.clone())?;
        for key in &page.keys {
            let Some(run) = key_run(key) else {
                continue;
            };
            let Some(bytes) = storage::get(host, key.clone())? else {
                continue;
            };
            if head_identity(&bytes).is_ok_and(|identity| identity.project == project) {
                runs.push(run);
            }
        }
        if !page.more {
            return Ok(runs);
        }
        after = page.keys.last().cloned();
    }
    Err(failed("workflow_resume_pages"))
}

/// Cancels every run of a project, running, paused or failed, and takes its entries off the
/// banner, all or nothing. Inputs: the host and the project.
///
/// # Errors
///
/// The refusal of a cancel or of the bus.
pub fn forget_project(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    for run in runs_of(host, project)? {
        cancel(host, run)?;
        keep_code(host, run, None)?;
    }
    let mut items = read(host)?;
    let held = items.len();
    items.retain(|item| item.project != project);
    if items.len() == held {
        return Ok(());
    }
    write(host, &items)
}

/// Emits a run's end with a reason of the owner's and frees it. Inputs: the host, the run,
/// its head's bytes and the reason.
fn close(host: &dyn sdk::Host, run: u64, bytes: &[u8], reason: &str) -> Result<(), Refusal> {
    let gaps = head_identity(bytes).map_err(failed)?.gaps;
    workflow::emit_batch(
        host,
        &[Emitted::WorkflowRunEnded(WorkflowRunEnded {
            run,
            reason: reason.into(),
            gaps,
        })],
    )?;
    end(host, run)
}

#[cfg(test)]
mod bounds_tests {
    use super::{PAUSED_BYTES_MAX, is_code};

    #[test]
    fn a_code_is_lowercase_digits_and_underscores_within_its_bytes() {
        assert!(is_code("a_9"));
        assert!(is_code(&"a".repeat(PAUSED_BYTES_MAX)));
        assert!(!is_code(&"a".repeat(PAUSED_BYTES_MAX + 1)));
        for text in ["", "A", "a-b", "a b", "é", "a."] {
            assert!(!is_code(text), "{text:?}");
        }
    }
}
