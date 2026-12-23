use crate::graph::{BlockKind, Graph};
use crate::head::{Head, Pending, decode_head, head_identity};
use crate::serve::{KEY_PAGES_MAX, failed, key_run, load, run_key};
use crate::transit::{self, Event};
use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::storage;

/// One agent step a live run waits on: who finishes it and with what role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStep {
    pub run: u64,
    pub step: u32,
    pub project: String,
    pub workflow: String,
    pub block: String,
    pub role: String,
    pub item: Option<u16>,
    pub item_text: Option<String>,
}

/// Lists every agent step the live runs wait on, read from the heads alone, so a dropped
/// announce loses nothing. A paused run, a run that already ended and a run whose graph
/// changed are left out. Input: the host bound to the workflow plugin. Output: the steps in
/// run order, a codec refusal, `workflow_resume_pages`, or the bus refusal.
pub fn agent_steps(host: &dyn sdk::Host) -> Result<Vec<AgentStep>, Refusal> {
    let mut steps = Vec::new();
    walk(host, |run, graph, head| {
        waited(graph, run, head, &mut steps)
    })?;
    Ok(steps)
}

/// The project and workflow of every run that is neither paused nor ended. Input: the host
/// bound to the workflow plugin. Output: them in run order, or [`agent_steps`]'s refusals.
pub fn running_runs(host: &dyn sdk::Host) -> Result<Vec<(String, String)>, Refusal> {
    let mut runs = Vec::new();
    walk(host, |_, _, head| {
        runs.push((head.project.clone(), head.workflow.clone()));
        Ok(())
    })?;
    Ok(runs)
}

/// Visits each run that is neither paused nor ended and whose graph is unchanged.
fn walk(
    host: &dyn sdk::Host,
    mut visit: impl FnMut(u64, &Graph, &Head) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    let mut after: Option<String> = None;
    for _ in 0..KEY_PAGES_MAX {
        let page = storage::keys(host, after.clone())?;
        for run in page.keys.iter().filter_map(|key| key_run(key)) {
            let Some(bytes) = storage::get(host, run_key(run))? else {
                continue;
            };
            let identity = head_identity(&bytes).map_err(failed)?;
            if identity.paused.is_some() || matches!(identity.pending, Some(Pending::End(_))) {
                continue;
            }
            let Some(loaded) = load(host, &identity.workflow)? else {
                continue;
            };
            if loaded.hash != identity.graph_hash {
                continue;
            }
            let head = decode_head(&loaded.graph, &bytes).map_err(failed)?;
            visit(run, &loaded.graph, &head)?;
        }
        if !page.more {
            return Ok(());
        }
        after = page.keys.last().cloned();
    }
    Err(failed("workflow_resume_pages"))
}

/// Adds the agent steps one head waits on. Inputs: the graph, the run, its head and the
/// list to extend.
fn waited(graph: &Graph, run: u64, head: &Head, steps: &mut Vec<AgentStep>) -> Result<(), Refusal> {
    for event in transit::announces(graph, head).map_err(failed)? {
        let Event::BlockStarted {
            step,
            block,
            index,
            item,
            ..
        } = event
        else {
            continue;
        };
        let block = &graph.blocks[usize::from(block)];
        let BlockKind::Agent { role } = &block.kind else {
            continue;
        };
        steps.push(AgentStep {
            run,
            step,
            project: head.project.clone(),
            workflow: head.workflow.clone(),
            block: block.name.clone(),
            role: role.clone(),
            item: index.map(u16::from),
            item_text: item,
        });
    }
    Ok(())
}
