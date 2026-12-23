use super::{Floor, HostEmits};
use crate::gateway::HostRefusals;
use crate::sdk_storage::{HostLog, StorageCaps};
use bus_gateway::Emits;
use bus_gateway::{AllOn, Caller, EMIT_BATCH_MAX, Gateway, Grants};
use kernel_common::names::ENGINE_DATABASE;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_storage::StorageError;
use kernel_storage::namespace::{self, PLUGINS};
use kernel_storage::plugin_emits::{self, DAY_MS, EMITS_PER_MINUTE_MAX, MINUTE_MS};
use kernel_storage::state_log::{BODY_BYTES_MAX, FenceCheck, TOMBSTONE};
use rusqlite::{Connection, Transaction};
use sdk::generated::{storage, workflow};
use sdk::{Refusal, Tier};
use sdk_host::generated::Served;
use sdk_host::{Bound, Providers};
use std::cell::Cell;

/// The plugin that serves `workflow` and emits.
pub(crate) const FLOW: &str = "flow";

/// A plugin that only calls the served `workflow.resume`.
pub(crate) const ASKER: &str = "asker";

/// The storage permissions FLOW holds.
const STORE: &[&str] = &["storage.read", "storage.write"];

/// The permission ASKER holds.
const RESUME: &[&str] = &["workflow.resume"];

/// An event `workflow.resume` declares, and the kind the log stores it under.
pub(crate) const ENDED: &str = "WorkflowRunEnded";
pub(crate) const ENDED_STORED: &str = "plugin.flow.WorkflowRunEnded";

/// A second event `workflow.resume` declares, and its stored kind.
const STEPPED: &str = "WorkflowStepped";
const STEPPED_STORED: &str = "plugin.flow.WorkflowStepped";

/// The stored kind of the event the served row emits.
const STARTED_STORED: &str = "plugin.flow.WorkflowBlockStarted";

/// The budget minute the rows emit in, and its time.
pub(crate) const MINUTE: i64 = 1_000;
pub(crate) const AT: u64 = MINUTE as u64 * MINUTE_MS;

/// The budget refusal and the one code of every other refusal of the sink.
const BUDGET: &str = "capability_emit_budget";
const LOG: &str = "capability_emit_log";

/// A host store at revision 0: `state` and `events` as the kernel's store fixture builds
/// them, with the namespace and emit tables. Output: its folder and connection.
pub(crate) fn store() -> (tempfile::TempDir, Connection) {
    let temp = tempfile::tempdir().unwrap();
    let db = Connection::open(temp.path().join(ENGINE_DATABASE)).unwrap();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
         INSERT INTO state VALUES (1, 0);
         CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);",
    )
    .unwrap();
    namespace::initialize(&db).unwrap();
    plugin_emits::initialize(&db).unwrap();
    (temp, db)
}

/// The `events` body the rows' writes publish. Input: the revision. Output: the text.
pub(crate) fn body(revision: u64) -> Result<String, StorageError> {
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"row-{revision}","client_id":"row"}}"#
    ))
}

/// A fence that passes every check. Output: the hook.
pub(crate) fn passing() -> FenceCheck {
    Box::new(|_| Ok(()))
}

/// A fence that refuses every check. Output: the hook.
fn refusing() -> FenceCheck {
    Box::new(|_| Err(StorageError("row_fence_refused".to_owned())))
}

/// The floor of a store with nothing pending. Input: the transaction. Output: none.
fn no_floor(_: &Transaction<'_>) -> Result<Option<u64>, StorageError> {
    Ok(None)
}

/// A floor that cannot be read. Input: the transaction. Output: the refusal.
fn failing_floor(_: &Transaction<'_>) -> Result<Option<u64>, StorageError> {
    Err(StorageError("row_floor_failed".to_owned()))
}

/// The grants the rows run under: FLOW serves `workflow`, ASKER calls it. Output: the table.
pub(crate) fn grants() -> Grants {
    Grants::new_serving(
        &[(ASKER, Tier::T1, RESUME), (FLOW, Tier::T1, STORE)],
        &[("workflow", FLOW)],
        &PERMISSIONS,
    )
    .expect("the row grants build")
}

/// Runs FLOW's call for `workflow.resume` on a gateway whose sink is the host's. Inputs: the
/// log, the time, the floor and the call. Output: its result.
pub(crate) fn call(
    log: &HostLog<'_, '_>,
    at_ms: u64,
    floor: Floor<'_>,
    run: impl FnOnce(Caller<'_>) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    let grants = grants();
    let refusals = HostRefusals::new();
    let sink = HostEmits::new(log, at_ms, floor);
    let gateway = Gateway::new(&grants, &refusals, &AllOn).with_emits(&sink);
    gateway.bind_for(FLOW, &workflow::RESUME, run)
}

/// Emits a batch at [`AT`] with nothing pending. Inputs: the log and the events. Output: the
/// result.
pub(crate) fn emit(log: &HostLog<'_, '_>, events: &[(&'static str, &[u8])]) -> Result<(), Refusal> {
    call(log, AT, &no_floor, |caller| caller.emit_batch(events))
}

/// The failure with a code. Input: the code. Output: the refusal.
pub(crate) fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

/// Every logged event as aggregate, kind, revision and body, in seq order; none when the
/// store has no log yet. Input: the store. Output: them.
pub(crate) fn logged(db: &Connection) -> Vec<(String, String, i64, Vec<u8>)> {
    let made: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='state_log'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    if made == 0 {
        return Vec::new();
    }
    db.prepare("SELECT aggregate, kind, revision, body FROM state_log ORDER BY seq")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// The logged kinds with their revisions, in seq order. Input: the store. Output: them.
fn kinds(db: &Connection) -> Vec<(String, i64)> {
    logged(db)
        .into_iter()
        .map(|(_, kind, revision, _)| (kind, revision))
        .collect()
}

/// The `state` revision and the number of `events` rows. Input: the store. Output: both.
fn counts(db: &Connection) -> (i64, i64) {
    db.query_row(
        "SELECT revision, (SELECT count(*) FROM events) FROM state WHERE id=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

/// Every budget row as plugin, minute and count. Input: the store. Output: them.
fn budget(db: &Connection) -> Vec<(String, i64, i64)> {
    db.prepare("SELECT plugin, minute, count FROM plugin_emit_minutes ORDER BY plugin, minute")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// The budget rows of FLOW alone, with a count in [`MINUTE`]. Input: the count. Output: them.
fn counted(count: i64) -> Vec<(String, i64, i64)> {
    vec![(FLOW.to_owned(), MINUTE, count)]
}

/// Uses up part of FLOW's [`MINUTE`]. Inputs: the store and the count. Output: none.
fn spent(db: &Connection, count: u64) {
    let written = plugin_emits::admit(db, FLOW, AT, count).unwrap();
    assert_eq!(written, plugin_emits::Admitted::FirstOfMinute);
}

/// The number of namespace records. Input: the store. Output: it.
fn records(db: &Connection) -> i64 {
    db.query_row("SELECT count(*) FROM plugin_records", [], |row| row.get(0))
        .unwrap()
}

/// `storage.put` of one record as FLOW, through the same log. Input: the log. Output: the
/// result.
fn put(log: &HostLog<'_, '_>) -> Result<(), Refusal> {
    let grants = grants();
    let refusals = HostRefusals::new();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let provider = StorageCaps::new(log, AT);
    let providers = Providers {
        storage: &provider,
        ..Providers::NONE
    };
    let host = Bound::new(gateway.bind(FLOW), &providers);
    storage::put(&host, "run/1".to_owned(), b"head".to_vec())
}

/// The plugin code serving `workflow`: `resume` puts one record and emits one event, every
/// other call fails.
struct PutAndEmit;

/// The failure of a served call no row makes. Output: the refusal.
fn unserved() -> Refusal {
    failed("row_unserved")
}

impl workflow::Serve for PutAndEmit {
    fn start(
        &self,
        _: &dyn sdk::Host,
        _: &'static str,
        _: String,
        _: String,
        _: Vec<u8>,
    ) -> Result<u64, Refusal> {
        Err(unserved())
    }

    fn status(
        &self,
        _: &dyn sdk::Host,
        _: &'static str,
        _: u64,
    ) -> Result<workflow::RunView, Refusal> {
        Err(unserved())
    }

    fn runs(
        &self,
        _: &dyn sdk::Host,
        _: &'static str,
        _: Option<u64>,
        _: u16,
    ) -> Result<workflow::RunPage, Refusal> {
        Err(unserved())
    }

    fn block_done(
        &self,
        _: &dyn sdk::Host,
        _: &'static str,
        _: u64,
        _: u32,
        _: String,
        _: Option<u16>,
        _: workflow::Outcome,
        _: Vec<u8>,
    ) -> Result<workflow::BlockDone, Refusal> {
        Err(unserved())
    }

    fn cancel(&self, _: &dyn sdk::Host, _: &'static str, _: u64) -> Result<(), Refusal> {
        Err(unserved())
    }

    fn recovery(
        &self,
        _: &dyn sdk::Host,
        _: &'static str,
        _: String,
    ) -> Result<workflow::RecoveryBanner, Refusal> {
        unreachable!("no row reads the banner")
    }

    fn retry(&self, _: &dyn sdk::Host, _: &'static str, _: u64) -> Result<(), Refusal> {
        unreachable!("no row retries")
    }

    fn dismiss(&self, _: &dyn sdk::Host, _: &'static str, _: u64) -> Result<(), Refusal> {
        unreachable!("no row dismisses")
    }

    fn resume(&self, host: &dyn sdk::Host, _: &'static str) -> Result<u32, Refusal> {
        storage::put(host, "run/1".to_owned(), b"head".to_vec())?;
        let started = workflow::WorkflowBlockStarted {
            run: 1,
            step: 0,
            block: "first".to_owned(),
            kind: "agent".to_owned(),
            index: None,
            item: None,
        };
        workflow::emit_workflow_block_started(host, &started)?;
        Ok(1)
    }
}

#[test]
fn an_emit_inside_a_served_call_is_appended_under_plugins_in_the_request_transaction() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        assert_eq!(emit(&log, &[(ENDED, b"{\"run\":1}")]), Ok(()));
        assert!(log.healthy().is_ok());
    }
    tx.commit().unwrap();
    assert_eq!(
        logged(&db),
        vec![(
            PLUGINS.name().to_owned(),
            ENDED_STORED.to_owned(),
            1,
            b"{\"run\":1}".to_vec()
        )]
    );
    assert_eq!(counts(&db), (1, 1));
    assert_eq!(budget(&db), counted(1));
}

#[test]
fn an_emit_and_a_storage_put_in_one_served_call_log_at_one_revision_and_roll_back_together() {
    for kept in [true, false] {
        let (_temp, mut db) = store();
        let tx = db.transaction().unwrap();
        {
            let log = HostLog::writing(&tx, passing(), body);
            let grants = grants();
            let refusals = HostRefusals::new();
            let sink = HostEmits::new(&log, AT, &no_floor);
            let gateway = Gateway::new(&grants, &refusals, &AllOn).with_emits(&sink);
            let provider = StorageCaps::new(&log, AT);
            let providers = Providers {
                storage: &provider,
                ..Providers::NONE
            };
            let served = Served {
                workflow: &PutAndEmit,
                ..Served::NONE
            };
            let host = Bound::serving(gateway.bind(ASKER), &providers, &served);
            assert_eq!(workflow::resume(&host), Ok(1));
        }
        if !kept {
            tx.rollback().unwrap();
            assert!(logged(&db).is_empty());
            assert_eq!((records(&db), counts(&db)), (0, (0, 0)));
            assert!(budget(&db).is_empty());
            continue;
        }
        tx.commit().unwrap();
        let both = [("RecordPut", 1), (STARTED_STORED, 1)];
        assert_eq!(kinds(&db), both.map(|(kind, at)| (kind.to_owned(), at)));
        assert_eq!((records(&db), counts(&db)), (1, (1, 1)));
        assert_eq!(budget(&db), counted(1));
    }
}

#[test]
fn a_rolled_back_request_leaves_no_event_and_no_budget_count() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        assert_eq!(emit(&log, &[(ENDED, b"{}")]), Ok(()));
    }
    assert_eq!(budget(&tx), counted(1));
    tx.rollback().unwrap();
    assert!(logged(&db).is_empty());
    assert_eq!(counts(&db), (0, 0));
    assert!(budget(&db).is_empty());
}

#[test]
fn a_batch_that_fits_the_budget_appends_all_in_order() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        let batch: [(&'static str, &[u8]); 3] = [(ENDED, b"1"), (STEPPED, b"2"), (ENDED, b"3")];
        assert_eq!(emit(&log, &batch), Ok(()));
    }
    tx.commit().unwrap();
    let rows: Vec<(String, Vec<u8>)> = logged(&db)
        .into_iter()
        .map(|(_, kind, _, body)| (kind, body))
        .collect();
    let wanted = [
        (ENDED_STORED, b"1"),
        (STEPPED_STORED, b"2"),
        (ENDED_STORED, b"3"),
    ];
    assert_eq!(
        rows,
        wanted.map(|(kind, body)| (kind.to_owned(), body.to_vec()))
    );
    assert_eq!(counts(&db), (1, 1));
    assert_eq!(budget(&db), counted(3));
}

#[test]
fn a_batch_one_over_the_budget_appends_none_and_counts_none() {
    let (_temp, mut db) = store();
    spent(&db, EMITS_PER_MINUTE_MAX - 2);
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        let batch: [(&'static str, &[u8]); 3] = [(ENDED, b"{}"); 3];
        assert_eq!(emit(&log, &batch), Err(failed(BUDGET)));
        assert!(logged(&tx).is_empty());
        assert_eq!(budget(&tx), counted(598));
        assert_eq!(emit(&log, &batch[..2]), Ok(()));
    }
    tx.commit().unwrap();
    assert_eq!(logged(&db).len(), 2);
    assert_eq!(budget(&db), counted(600));
}

#[test]
fn a_budget_refusal_keeps_the_transactions_other_writes() {
    let (_temp, mut db) = store();
    spent(&db, EMITS_PER_MINUTE_MAX);
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        assert_eq!(put(&log), Ok(()));
        assert_eq!(emit(&log, &[(ENDED, b"{}")]), Err(failed(BUDGET)));
        assert!(log.healthy().is_ok(), "a refused emit keeps the log usable");
    }
    tx.commit().unwrap();
    assert_eq!(kinds(&db), vec![("RecordPut".to_owned(), 1)]);
    assert_eq!((records(&db), counts(&db)), (1, (1, 1)));
    assert_eq!(budget(&db), counted(600));
}

#[test]
fn a_batch_over_the_gateway_limit_is_refused_before_the_sink_and_counts_none() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        let batch: [(&'static str, &[u8]); EMIT_BATCH_MAX + 1] = [(ENDED, b"{}"); 129];
        assert_eq!(
            emit(&log, &batch),
            Err(failed("capability_emit_batch_too_large"))
        );
        assert!(!log.is_open());
    }
    tx.commit().unwrap();
    assert!(logged(&db).is_empty());
    assert_eq!(counts(&db), (0, 0));
    assert!(budget(&db).is_empty());
}

#[test]
fn an_emit_in_a_reading_log_is_refused_before_any_statement() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::reading(&tx);
        assert_eq!(emit(&log, &[(ENDED, b"{}")]), Err(failed(LOG)));
        assert!(log.healthy().is_ok());
    }
    tx.commit().unwrap();
    assert!(logged(&db).is_empty());
    assert_eq!(counts(&db), (0, 0));
    assert!(budget(&db).is_empty());
}

#[test]
fn a_poisoned_log_refuses_every_later_emit() {
    let (_temp, mut db) = store();
    {
        let tx = db.transaction().unwrap();
        let log = HostLog::writing(&tx, passing(), body);
        let closed = log.with(|_| {
            tx.execute_batch("RELEASE plugin_storage")
                .map_err(|failed| StorageError(failed.to_string()))
        });
        assert!(closed.is_err() && log.healthy().is_err());
        for _ in 0..2 {
            assert_eq!(emit(&log, &[(ENDED, b"{}")]), Err(failed(LOG)));
        }
        assert!(budget(&tx).is_empty());
    }
    let tx = db.transaction().unwrap();
    tx.execute_batch("COMMIT").unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    for _ in 0..2 {
        assert_eq!(emit(&log, &[(ENDED, b"{}")]), Err(failed(LOG)));
        assert!(log.healthy().is_err());
    }
    assert!(tx.is_autocommit(), "no savepoint opened a transaction");
    assert!(logged(&tx).is_empty());
    assert!(budget(&tx).is_empty());
}

#[test]
fn a_refused_first_emit_leaves_no_appender_and_the_next_write_logs_at_the_next_revision() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        assert_eq!(
            call(&log, AT, &failing_floor, |caller| caller.emit(ENDED, b"{}")),
            Err(failed(LOG))
        );
        assert!(!log.is_open(), "the refused emit's appender is forgotten");
        assert_eq!(counts(&tx), (0, 0));
        assert!(logged(&tx).is_empty());
        assert!(budget(&tx).is_empty(), "the refused emit's count is undone");
        assert_eq!(emit(&log, &[(ENDED, b"{}")]), Ok(()));
        assert!(log.is_open() && log.healthy().is_ok());
    }
    tx.commit().unwrap();
    assert_eq!(kinds(&db), vec![(ENDED_STORED.to_owned(), 1)]);
    assert_eq!(counts(&db), (1, 1));
    assert_eq!(budget(&db), counted(1));
}

#[test]
fn the_first_emit_of_a_minute_prunes_past_the_keep_days_and_stops_at_the_floor() {
    let late = 40 * DAY_MS;
    for (floor, gone) in [
        (None, [true, true, false, false]),
        (Some(1), [true, false, false, false]),
    ] {
        let (_temp, mut db) = store();
        let read = Cell::new(0_u32);
        let named = |_: &Transaction<'_>| -> Result<Option<u64>, StorageError> {
            read.set(read.get() + 1);
            Ok(floor)
        };
        for at_ms in [DAY_MS, DAY_MS + MINUTE_MS, late, late + 1] {
            let tx = db.transaction().unwrap();
            {
                let log = HostLog::writing(&tx, passing(), body);
                let sent = call(&log, at_ms, &named, |caller| caller.emit(ENDED, b"{}"));
                assert_eq!(sent, Ok(()), "{floor:?} {at_ms}");
            }
            tx.commit().unwrap();
        }
        let pruned: Vec<bool> = logged(&db)
            .iter()
            .map(|(_, _, _, body)| body.as_slice() == TOMBSTONE)
            .collect();
        assert_eq!(pruned, gone, "{floor:?}");
        assert_eq!(read.get(), 3, "the fourth emit is not first of its minute");
    }
}

#[test]
fn every_refusal_the_host_sink_returns_is_one_the_engine_sink_returns() {
    let full = format!("INSERT INTO plugin_emit_minutes VALUES ('{FLOW}', {MINUTE}, 600)");
    let no_budget = "DROP TABLE plugin_emit_minutes";
    let no_days = "DROP TABLE plugin_events_keep_settings";
    let cases: [(&str, FenceCheck, Floor<'_>, &str); 5] = [
        (&full, passing(), &no_floor, BUDGET),
        ("", refusing(), &no_floor, LOG),
        (no_budget, passing(), &no_floor, LOG),
        (no_days, passing(), &no_floor, LOG),
        ("", passing(), &failing_floor, LOG),
    ];
    for (index, (ready, fence, floor, code)) in cases.into_iter().enumerate() {
        let (_temp, mut db) = store();
        db.execute_batch(ready).unwrap();
        let tx = db.transaction().unwrap();
        let log = HostLog::writing(&tx, fence, body);
        assert_eq!(
            call(&log, AT, floor, |caller| caller.emit(ENDED, b"{}")),
            Err(failed(code)),
            "case {index}"
        );
        assert!(!log.is_open() && log.healthy().is_ok(), "case {index}");
        assert!(logged(&tx).is_empty(), "case {index}");
        assert_eq!(counts(&tx), (0, 0), "case {index}");
    }
}

#[test]
fn a_batch_refused_part_way_leaves_the_requests_allowance_as_it_was() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    assert_eq!(emit(&log, &[(ENDED, b"{}")]), Ok(()));
    let spent = |log: &HostLog<'_, '_>| log.with(|appender| Ok(appender.appended())).unwrap();
    assert_eq!(spent(&log), 1);
    let oversize = vec![b'x'; BODY_BYTES_MAX + 1];
    let sink = HostEmits::new(&log, AT, &no_floor);
    for _ in 0..3 {
        let refused = sink.emitted(FLOW, &[(ENDED, b"{}"), (STEPPED, oversize.as_slice())]);
        assert_eq!(refused, Err(failed(LOG)));
        assert_eq!(spent(&log), 1, "the refused batch spent nothing");
    }
    assert_eq!(emit(&log, &[(ENDED, b"{}")]), Ok(()));
    assert_eq!(spent(&log), 2);
    drop(log);
    tx.commit().unwrap();
    assert_eq!(logged(&db).len(), 2);
}
