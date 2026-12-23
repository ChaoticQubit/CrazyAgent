use super::{Job, Tick, prune_job};
use crate::sdk_emit::tests::{ENDED, body, call, logged, passing, store};
use crate::sdk_storage::HostLog;
use crate::serving::Serving;
use kernel_storage::StorageError;
use kernel_storage::plugin_emits::DAY_MS;
use kernel_storage::state_log::TOMBSTONE;
use rusqlite::{Connection, Transaction};
use std::collections::HashSet;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread::ThreadId;

/// Runs a future to its end on a runtime of one thread, as the daemon does. Input: the
/// future. Output: its output.
fn block_on<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

/// A job that does nothing and passes. Input: its name. Output: the job.
fn idle(name: &'static str) -> Job {
    Job::new(name, || Ok(()))
}

/// The store's writer beside the test's own connection. Input: the store's folder. Output:
/// the connection.
fn writer(folder: &Path) -> Connection {
    Connection::open(folder.join(kernel_common::names::ENGINE_DATABASE)).unwrap()
}

/// Logs one old event of the bundled workflow plugin in its own request. Input: the store.
/// Output: none.
fn log_old(db: &mut Connection) {
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        let none = |_: &Transaction<'_>| -> Result<Option<u64>, StorageError> { Ok(None) };
        call(&log, DAY_MS, &none, |caller| caller.emit(ENDED, b"{}")).unwrap();
    }
    tx.commit().unwrap();
}

#[test]
fn the_periodic_prune_is_the_first_job_and_the_rest_follow_in_the_order_added() {
    let (temp, _db) = store();
    let tick = Tick::new(prune_job(writer(temp.path())))
        .with(idle("drain"))
        .with(idle("resume"));
    assert_eq!(tick.names(), ["prune", "drain", "resume"]);
}

#[test]
#[should_panic(expected = "a tick job name is held once")]
fn a_second_job_of_one_name_panics() {
    let _ = Tick::new(idle("prune")).with(idle("prune"));
}

#[test]
#[should_panic(expected = "the periodic prune is the first job")]
fn a_tick_that_does_not_start_with_the_prune_panics() {
    let _ = Tick::new(idle("drain"));
}

#[test]
#[should_panic(expected = "a tick job has a name")]
fn a_job_without_a_name_panics() {
    let _ = idle("");
}

#[test]
fn each_job_of_a_round_runs_on_a_blocking_task_of_its_own_at_the_same_time() {
    let meeting = Arc::new(Barrier::new(3));
    let threads: Arc<Mutex<Vec<ThreadId>>> = Arc::default();
    let meeting_job = |name: &'static str| {
        let meeting = Arc::clone(&meeting);
        let threads = Arc::clone(&threads);
        Job::new(name, move || {
            threads.lock().unwrap().push(std::thread::current().id());
            meeting.wait();
            Ok(())
        })
    };
    let tick = Tick::new(meeting_job("prune"))
        .with(meeting_job("drain"))
        .with(meeting_job("resume"));
    block_on(tick.once(|_, _| panic!("no job failed")));
    let seen = threads.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    assert!(!seen.contains(&std::thread::current().id()));
    let distinct: HashSet<ThreadId> = seen.into_iter().collect();
    assert_eq!(distinct.len(), 3, "three jobs, three threads");
}

#[test]
fn a_failed_or_panicked_job_is_reported_and_the_others_still_run() {
    let ran = Arc::new(AtomicUsize::new(0));
    let counted = {
        let ran = Arc::clone(&ran);
        Job::new("drain", move || {
            ran.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    };
    let tick = Tick::new(Job::new("prune", || {
        Err(StorageError("host_prune_store".to_owned()))
    }))
    .with(Job::new("boom", || panic!("a job panics")))
    .with(counted);
    let mut reported: Vec<(String, String)> = Vec::new();
    block_on(tick.once(|name, code| reported.push((name.to_owned(), code.to_owned()))));
    reported.sort();
    assert_eq!(
        reported,
        [
            ("prune".to_owned(), "host_prune_store".to_owned()),
            ("tick".to_owned(), "host_tick_job_panicked".to_owned()),
        ]
    );
    assert_eq!(ran.load(Ordering::SeqCst), 1);
}

#[test]
fn a_run_goes_again_after_each_wait_that_says_so_and_ends_on_the_one_that_does_not() {
    let rounds = Arc::new(AtomicUsize::new(0));
    let tick = Tick::new(Job::new("prune", {
        let rounds = Arc::clone(&rounds);
        move || {
            rounds.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }));
    let mut waits = 0;
    block_on(tick.run(
        || {
            waits += 1;
            let again = waits < 3;
            async move { again }
        },
        |_, _| panic!("no job failed"),
    ));
    assert_eq!(rounds.load(Ordering::SeqCst), 3);
}

#[test]
fn the_prune_job_tombstones_an_old_event_with_no_emit() {
    let (temp, mut db) = store();
    log_old(&mut db);
    let tick = Tick::new(prune_job(writer(temp.path())));
    block_on(tick.once(|name, code| panic!("{name} failed: {code}")));
    let rows = logged(&db);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].3.as_slice(), TOMBSTONE);
}

#[test]
fn serve_runs_one_round_and_ends_when_the_host_has_stopped() {
    let (temp, mut db) = store();
    log_old(&mut db);
    let serving = Arc::new(Serving::new());
    serving.stop();
    block_on(Tick::new(prune_job(writer(temp.path()))).serve(Arc::clone(&serving)));
    assert_eq!(logged(&db)[0].3.as_slice(), TOMBSTONE);
}
