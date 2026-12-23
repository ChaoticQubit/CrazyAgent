use crate::graph::{BlockKind, Graph};
use crate::head::Head;
use crate::transit::{self, Caller, EVENTS_MAX, Event, Outcome};
use alloc::format;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::questions::{self, NewQuestion, QuestionKind};

/// Asks the owner the question of the run's live block, when that block is an `ask_owner`,
/// under the key `<run>.<step>`, so asking again for the same step adds nothing. Inputs:
/// the host, the graph, the run and its head. Output: the open question's id, none for
/// another block, or the refusal of the ask.
pub(crate) fn question(
    host: &dyn sdk::Host,
    graph: &Graph,
    run: u64,
    head: &Head,
) -> Result<Option<u64>, Refusal> {
    let Some(live) = head.live else {
        return Ok(None);
    };
    let BlockKind::AskOwner {
        question, options, ..
    } = &graph.blocks[usize::from(live)].kind
    else {
        return Ok(None);
    };
    let new = NewQuestion {
        project: head.project.clone(),
        key: format!("{run}.{}", head.step),
        run,
        workflow: head.workflow.clone(),
        question: question.clone(),
        kind: QuestionKind::Single,
        options: options.clone(),
        recommended: None,
        context: None,
    };
    questions::ask(host, new).map(Some)
}

/// Takes back the open question of a run's live block. Asking again for the same step
/// names that question, which is withdrawn at its first version. Inputs: the host, the
/// graph, the run and its head. Output: Ok, or the bus refusal.
pub(crate) fn withdraw(
    host: &dyn sdk::Host,
    graph: &Graph,
    run: u64,
    head: &Head,
) -> Result<(), Refusal> {
    if let Some(id) = question(host, graph, run, head)? {
        questions::withdraw(host, id, 1)?;
    }
    Ok(())
}

/// Asks the question a finished step landed on. A rejected ask fails that block, so the run
/// follows its edges and waits on no question that does not exist; the block it lands on
/// next is asked in turn. Inputs: the host, the graph, the run, and the head and events of
/// the step, both extended in place. Output: Ok, or the ask's refusal when it is not a
/// rejection, or when failing blocks would pass one batch's events.
pub(crate) fn raise(
    host: &dyn sdk::Host,
    graph: &Graph,
    run: u64,
    next: &mut Option<Head>,
    events: &mut Vec<Event>,
) -> Result<(), Refusal> {
    while let Some(head) = next {
        let refusal = match question(host, graph, run, head) {
            Ok(_) => break,
            Err(refusal @ Refusal::Rejected { .. }) => refusal,
            Err(other) => return Err(other),
        };
        let live = head.live.expect("only a live block is asked");
        let (after, more) = transit::finish(
            graph,
            head,
            head.step,
            live,
            None,
            Outcome::Failed,
            &[],
            Caller::Engine,
        )
        .map_err(|_| refusal.clone())?;
        events.extend(more);
        if events.len() > EVENTS_MAX {
            return Err(refusal);
        }
        *next = after;
    }
    Ok(())
}
