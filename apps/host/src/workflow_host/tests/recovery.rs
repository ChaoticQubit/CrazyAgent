use super::{announced, events, finish, rig, start, two_kinds};
use crate::serving::Serving;
use crate::workflow_host::write;
use bus_gateway::AllOn;
use crazyagent_plugin_workflow::recovery::{
    CANCELLED, DISMISSED, RECOVERY_MAX, RUN_FAILED, forget_project, recovery_banner,
    recovery_dismiss, recovery_retry,
};
use crazyagent_plugin_workflow::{Delta, encode_delta, serve};
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::envelope::workflow::WorkflowRunEndedStored;
use sdk::generated::storage;
use sdk::generated::workflow::{self, BlockDone, Outcome, RecoveryItem};
use std::sync::Arc;

/// The banner of a project. Inputs: the store, the flag and the project. Output: its runs.
fn banner(db: &mut Connection, serving: &Arc<Serving>, project: &str) -> Vec<RecoveryItem> {
    write(db, &AllOn, serving, &workflow::RECOVERY, |host| {
        recovery_banner(host, project)
    })
    .expect("the banner reads")
    .runs
}

/// Retries a run. Inputs: the store, the flag and the run. Output: the runtime's answer.
fn retry(db: &mut Connection, serving: &Arc<Serving>, run: u64) -> Result<(), Refusal> {
    write(db, &AllOn, serving, &workflow::RETRY, |host| {
        recovery_retry(host, run)
    })
}

/// Dismisses a run. Inputs: the store, the flag and the run. Output: the runtime's answer.
fn dismiss(db: &mut Connection, serving: &Arc<Serving>, run: u64) -> Result<(), Refusal> {
    write(db, &AllOn, serving, &workflow::DISMISS, |host| {
        recovery_dismiss(host, run)
    })
}

/// The reasons the ended runs gave. Input: the store. Output: them.
fn ended(db: &Connection) -> Vec<String> {
    events::<WorkflowRunEndedStored>(db, "plugin.workflow.WorkflowRunEnded")
        .into_iter()
        .map(|event| event.reason)
        .collect()
}

/// A planning run whose planner failed. Inputs: the store and the flag. Output: the run.
fn failed_planning(db: &mut Connection, serving: &Arc<Serving>) -> u64 {
    let run = start(
        db,
        serving,
        "planning",
        encode_delta(&Delta { sets: Vec::new() }),
    );
    let block = announced(db).pop().expect("the planner is announced");
    assert_eq!(
        finish(db, serving, &block, Outcome::Failed),
        BlockDone::Accepted
    );
    run
}

/// A rejection of a code. Input: the code. Output: the refused result.
fn rejected(code: &str) -> Result<(), Refusal> {
    Err(Refusal::Rejected {
        code: code.to_owned(),
    })
}

/// A failed block keeps its run on its project's banner and on no other.
#[test]
fn a_failed_run_is_kept_for_its_project_banner() {
    let (_root, mut db, serving) = rig();
    let run = failed_planning(&mut db, &serving);
    assert_eq!(ended(&db), Vec::<String>::new());
    let runs = banner(&mut db, &serving, "p1");
    assert_eq!(runs.len(), 1);
    assert_eq!(
        (runs[0].run, runs[0].block.as_str(), runs[0].reason.as_str()),
        (run, "planner", RUN_FAILED)
    );
    assert!(runs[0].retry);
    assert!(banner(&mut db, &serving, "p2").is_empty());
}

/// Retry announces the failed block at a new step, the old finish is stale, and the run
/// then ends as any run does.
#[test]
fn a_retry_runs_the_failed_block_again() {
    let (_root, mut db, serving) = rig();
    let run = failed_planning(&mut db, &serving);
    let old = announced(&db).pop().unwrap();
    retry(&mut db, &serving, run).expect("the run retries");
    assert!(banner(&mut db, &serving, "p1").is_empty());
    let new = announced(&db).pop().unwrap();
    assert!(new.step > old.step);
    assert_eq!(
        finish(&mut db, &serving, &old, Outcome::Done),
        BlockDone::Stale
    );
    assert_eq!(
        finish(&mut db, &serving, &new, Outcome::Done),
        BlockDone::Accepted
    );
    assert_eq!(ended(&db), ["end"]);
    assert_eq!(
        retry(&mut db, &serving, run),
        rejected("workflow_run_unknown")
    );
}

/// A retry after a fan-out announces only the item that had not finished when it failed.
#[test]
fn a_retry_of_a_fan_out_announces_only_the_failed_item() {
    let (_root, mut db, serving) = rig();
    let run = start(&mut db, &serving, "research", two_kinds());
    let started = announced(&db);
    finish(&mut db, &serving, &started[0], Outcome::Done);
    finish(&mut db, &serving, &started[1], Outcome::Failed);
    retry(&mut db, &serving, run).expect("the run retries");
    let again = announced(&db).split_off(2);
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].item.as_deref(), Some("design_research"));
}

/// An item that fails before the last one finishes is held too, and only it runs again.
#[test]
fn an_early_failed_item_is_kept_and_retried() {
    let (_root, mut db, serving) = rig();
    let run = start(&mut db, &serving, "research", two_kinds());
    let started = announced(&db);
    finish(&mut db, &serving, &started[0], Outcome::Failed);
    finish(&mut db, &serving, &started[1], Outcome::Done);
    assert_eq!(ended(&db), Vec::<String>::new());
    assert_eq!(banner(&mut db, &serving, "p1").len(), 1);
    retry(&mut db, &serving, run).expect("the run retries");
    let again = announced(&db).split_off(2);
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].item.as_deref(), Some("market_research"));
    finish(&mut db, &serving, &again[0], Outcome::Done);
    assert_eq!(ended(&db), ["end"]);
}

/// A retried block that fails again stays on the banner with its reason, to be dismissed.
#[test]
fn a_second_failure_keeps_the_run_to_be_dismissed() {
    let (_root, mut db, serving) = rig();
    let run = failed_planning(&mut db, &serving);
    retry(&mut db, &serving, run).expect("the run retries");
    let again = announced(&db).pop().unwrap();
    finish(&mut db, &serving, &again, Outcome::Failed);
    assert_eq!(ended(&db), Vec::<String>::new());
    let runs = banner(&mut db, &serving, "p1");
    assert_eq!(runs.len(), 1);
    assert!(!runs[0].retry && !runs[0].reason.is_empty());
    assert_eq!(
        retry(&mut db, &serving, run),
        rejected("workflow_recovery_not_retryable")
    );
    dismiss(&mut db, &serving, run).expect("the run is dismissed");
    assert_eq!(ended(&db), [DISMISSED]);
    assert!(banner(&mut db, &serving, "p1").is_empty());
}

/// Dismiss ends the run and the next banner read is empty; a second dismiss is refused.
#[test]
fn a_dismissed_run_stays_off_the_banner() {
    let (_root, mut db, serving) = rig();
    let run = failed_planning(&mut db, &serving);
    dismiss(&mut db, &serving, run).expect("the run is dismissed");
    assert!(banner(&mut db, &serving, "p1").is_empty());
    assert_eq!(ended(&db), [DISMISSED]);
    let status = write(&mut db, &AllOn, &serving, &workflow::STATUS, |host| {
        serve::status(host, run)
    });
    assert!(status.is_err());
    assert_eq!(
        dismiss(&mut db, &serving, run),
        rejected("workflow_run_unknown")
    );
}

/// A run whose graph changed is listed once a finish finds it, cannot be retried and can
/// be dismissed.
#[test]
fn a_changed_graph_run_can_only_be_dismissed() {
    let (_root, mut db, serving) = rig();
    let run = start(
        &mut db,
        &serving,
        "planning",
        encode_delta(&Delta { sets: Vec::new() }),
    );
    let block = announced(&db).pop().unwrap();
    write(&mut db, &AllOn, &serving, &workflow::BLOCK_DONE, |host| {
        let key = format!("run/{run:020}");
        let mut bytes = storage::get(host, key.clone())?.expect("a head");
        let at = bytes
            .windows(8)
            .position(|window| window == b"planning")
            .expect("the head names its workflow");
        bytes[at + 8] ^= 1;
        storage::put(host, key, bytes)
    })
    .expect("the head is changed");
    assert_eq!(
        finish(&mut db, &serving, &block, Outcome::Done),
        BlockDone::Stale
    );
    let runs = banner(&mut db, &serving, "p1");
    assert_eq!(runs[0].reason, "workflow_graph_changed");
    assert!(!runs[0].retry);
    assert_eq!(
        retry(&mut db, &serving, run),
        rejected("workflow_recovery_not_retryable")
    );
    dismiss(&mut db, &serving, run).expect("the run is dismissed");
    assert_eq!(ended(&db), [DISMISSED]);
}

/// A run that fails while the record is full ends instead of waiting unseen.
#[test]
fn a_full_record_lets_a_failed_run_end() {
    let (_root, mut db, serving) = rig();
    for _ in 0..=RECOVERY_MAX {
        failed_planning(&mut db, &serving);
    }
    assert_eq!(banner(&mut db, &serving, "p1").len(), RECOVERY_MAX);
    assert_eq!(ended(&db), ["end"]);
}

#[test]
fn a_removed_project_runs_end_and_leave_the_shared_record() {
    let (_root, mut db, serving) = rig();
    for _ in 0..RECOVERY_MAX {
        failed_planning(&mut db, &serving);
    }
    let running = start(
        &mut db,
        &serving,
        "planning",
        encode_delta(&Delta { sets: Vec::new() }),
    );
    let other = write(&mut db, &AllOn, &serving, &workflow::START, |host| {
        let input = encode_delta(&Delta { sets: Vec::new() });
        serve::start(host, "p2".to_owned(), "planning".to_owned(), input)
    })
    .unwrap();

    write(&mut db, &AllOn, &serving, &workflow::CANCEL, |host| {
        forget_project(host, "p1")
    })
    .unwrap();

    assert!(banner(&mut db, &serving, "p1").is_empty());
    assert_eq!(ended(&db).len(), RECOVERY_MAX + 1);
    assert!(ended(&db).iter().all(|reason| reason == CANCELLED));
    let left = write(&mut db, &AllOn, &serving, &workflow::RESUME, |host| {
        Ok((
            serve::status(host, running),
            serve::status(host, other).is_ok(),
        ))
    })
    .unwrap();
    assert_eq!(
        left.0.map(|_| ()),
        Err(Refusal::Rejected {
            code: "workflow_run_unknown".to_owned(),
        })
    );
    assert!(left.1, "another project's run stays");
}
