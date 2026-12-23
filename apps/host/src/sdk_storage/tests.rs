use super::{HostLog, StorageCaps, at_revision, page};
use crate::gateway::HostRefusals;
use crate::security_caps::Absent;
use bus_gateway::{AllOn, Gateway, Grants};
use kernel_common::names::ENGINE_DATABASE;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_storage::StorageError;
use kernel_storage::namespace::{self, PLUGINS, RECORDS_PER_PLUGIN_MAX, VALUE_BYTES_MAX};
use kernel_storage::state_log::replay::replay;
use kernel_storage::state_log::{AggregateName, Draft, FenceCheck, TOMBSTONE};
use rusqlite::Connection;
use sdk::generated::{events, storage, workflow};
use sdk::{Refusal, Tier};
use sdk_host::generated::Served;
use sdk_host::{Bound, Providers};
use std::cell::Cell;

/// The plugin the rows mostly write as.
const FLOW: &str = "flow";

/// A second plugin holding the same storage grants, to prove namespaces stay apart.
const OTHER: &str = "other";

/// A plugin holding no permission.
const BARE: &str = "bare";

/// A plugin that only calls the served `workflow.resume`.
const ASKER: &str = "asker";

/// The storage permissions FLOW and OTHER hold.
const STORE: &[&str] = &["storage.read", "storage.write"];

/// The permissions BARE holds: none.
const HELD_NONE: &[&str] = &[];

/// The permission ASKER holds.
const RESUME: &[&str] = &["workflow.resume"];

/// The time every row's events carry.
const AT: u64 = 7;

/// The code every refusing fence of the rows answers.
const FENCED: &str = "row_fence_refused";

/// A real kernel store in WAL mode at revision 0: `state` and `events` as the kernel's
/// store fixture builds them, and the namespace tables. Output: its folder and connection.
fn store() -> (tempfile::TempDir, Connection) {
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
    (temp, db)
}

/// The `events` body the rows' writes publish. Input: the revision. Output: the text.
fn body(revision: u64) -> Result<String, StorageError> {
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"row-{revision}","client_id":"row"}}"#
    ))
}

/// A fence that passes every check. Output: the hook.
fn passing() -> FenceCheck {
    Box::new(|_| Ok(()))
}

/// A fence that refuses every check. Output: the hook.
fn refusing() -> FenceCheck {
    Box::new(|_| Err(StorageError(FENCED.to_owned())))
}

/// A fence that refuses only its check number `refused`, counted from 0, and passes every
/// other. Input: that number. Output: the hook.
fn refusing_check(refused: usize) -> FenceCheck {
    let seen = Cell::new(0_usize);
    Box::new(move |_| {
        let now = seen.get();
        seen.set(now + 1);
        match now == refused {
            true => Err(StorageError(FENCED.to_owned())),
            false => Ok(()),
        }
    })
}

/// The aggregate names the host writes and replays: the plugins' namespaces only. Input:
/// the stored name. Output: it, or none.
fn known(name: &str) -> Option<AggregateName> {
    (name == PLUGINS.name()).then_some(PLUGINS)
}

/// The grants the storage rows run under. Output: the table.
fn grants() -> Grants {
    Grants::new(&[
        (BARE, Tier::T1, HELD_NONE),
        (FLOW, Tier::T1, STORE),
        (OTHER, Tier::T1, STORE),
    ])
    .expect("the row grants build")
}

/// Calls one SDK function as `caller` through the real gateway, with the given provider
/// for `storage`. Inputs: the provider, the caller and the call. Output: its result.
fn call<T>(
    provider: &StorageCaps<'_, '_, '_>,
    caller: &'static str,
    act: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let grants = grants();
    let refusals = HostRefusals::new();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        storage: provider,
        ..Providers::NONE
    };
    act(&Bound::new(gateway.bind(caller), &providers))
}

/// `storage.put` as `caller`. Inputs: the provider, the caller, the key and the value.
/// Output: the result.
fn put(
    provider: &StorageCaps<'_, '_, '_>,
    caller: &'static str,
    key: &str,
    value: &[u8],
) -> Result<(), Refusal> {
    call(provider, caller, |host| {
        storage::put(host, key.to_owned(), value.to_vec())
    })
}

/// `storage.get` as `caller`. Inputs: the provider, the caller and the key. Output: the
/// result.
fn get(
    provider: &StorageCaps<'_, '_, '_>,
    caller: &'static str,
    key: &str,
) -> Result<Option<Vec<u8>>, Refusal> {
    call(provider, caller, |host| storage::get(host, key.to_owned()))
}

/// `storage.remove` as `caller`. Inputs: the provider, the caller and the key. Output: the
/// result.
fn remove(
    provider: &StorageCaps<'_, '_, '_>,
    caller: &'static str,
    key: &str,
) -> Result<bool, Refusal> {
    call(provider, caller, |host| {
        storage::remove(host, key.to_owned())
    })
}

/// `storage.keys` as `caller`. Inputs: the provider, the caller and the key to start
/// after. Output: the result.
fn keys(
    provider: &StorageCaps<'_, '_, '_>,
    caller: &'static str,
    after: Option<&str>,
) -> Result<storage::KeyPage, Refusal> {
    call(provider, caller, |host| {
        storage::keys(host, after.map(str::to_owned))
    })
}

/// The rejection a provider gives with a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// The failure a provider gives with a code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

/// Every logged event as seq, revision, kind and body, in seq order; none when the store
/// has no log yet. Input: the store. Output: them.
fn logged(db: &Connection) -> Vec<(i64, i64, String, Vec<u8>)> {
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
    db.prepare("SELECT seq, revision, kind, body FROM state_log ORDER BY seq")
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Every namespace record as plugin, key and value, in that order. Input: the store.
/// Output: them.
fn records(db: &Connection) -> Vec<(String, String, Vec<u8>)> {
    db.prepare("SELECT plugin, key, value FROM plugin_records ORDER BY plugin, key")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// The store's `state` revision. Input: the store. Output: it.
fn revision(db: &Connection) -> i64 {
    db.query_row("SELECT revision FROM state WHERE id=1", [], |row| {
        row.get(0)
    })
    .unwrap()
}

/// The cursors of the store's `events` rows, in order. Input: the store. Output: them.
fn cursors(db: &Connection) -> Vec<i64> {
    db.prepare("SELECT cursor FROM events ORDER BY cursor")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// One entry event under the plugins' aggregate, standing in for a request entry's own
/// append. Output: the draft.
fn entry_event() -> Draft<'static> {
    Draft {
        aggregate: PLUGINS,
        kind: "CallRefused",
        schema: 1,
        at_ms: AT,
        body: b"{}",
    }
}

/// The plugin code serving `workflow`: `resume` puts one record, every other call fails.
struct ServedPut;

/// The failure of a served call no row makes. Output: the refusal.
fn unserved() -> Refusal {
    failed("row_unserved")
}

impl workflow::Serve for ServedPut {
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
        storage::put(host, "served".to_owned(), b"by flow".to_vec())?;
        Ok(1)
    }
}

#[test]
fn a_plugin_reads_back_what_it_put() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    let provider = StorageCaps::new(&log, AT);
    assert_eq!(put(&provider, FLOW, "run/1", b"head"), Ok(()));
    assert_eq!(get(&provider, FLOW, "run/1"), Ok(Some(b"head".to_vec())));
}

#[test]
fn a_plugin_never_reads_another_plugins_key() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    let provider = StorageCaps::new(&log, AT);
    assert_eq!(put(&provider, FLOW, "k", b"flow"), Ok(()));
    assert_eq!(put(&provider, OTHER, "k", b"other"), Ok(()));
    assert_eq!(get(&provider, FLOW, "k"), Ok(Some(b"flow".to_vec())));
    assert_eq!(get(&provider, OTHER, "k"), Ok(Some(b"other".to_vec())));
    let page = keys(&provider, OTHER, None).unwrap();
    assert_eq!((page.keys, page.more), (vec!["k".to_owned()], false));
}

#[test]
fn put_over_32_kib_is_namespace_value_bounds() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    let provider = StorageCaps::new(&log, AT);
    let value = vec![0_u8; VALUE_BYTES_MAX + 1];
    assert_eq!(
        put(&provider, FLOW, "k", &value),
        Err(rejected("namespace_value_bounds"))
    );
}

#[test]
fn the_4097th_record_is_namespace_full() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    let provider = StorageCaps::new(&log, AT);
    for n in 0..RECORDS_PER_PLUGIN_MAX {
        assert_eq!(
            put(&provider, FLOW, &format!("k{n}"), &[1]),
            Ok(()),
            "record {n}"
        );
    }
    assert_eq!(
        put(&provider, FLOW, "last", &[1]),
        Err(rejected("namespace_full"))
    );
}

#[test]
fn remove_redacts_the_old_value_in_the_log() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        let provider = StorageCaps::new(&log, AT);
        assert_eq!(put(&provider, FLOW, "k", b"old"), Ok(()));
        assert_eq!(remove(&provider, FLOW, "k"), Ok(true));
        assert_eq!(remove(&provider, FLOW, "k"), Ok(false));
        assert!(log.healthy().is_ok());
    }
    tx.commit().unwrap();
    let rows = logged(&db);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].2.as_str(), rows[0].3.as_slice()),
        ("RecordPut", TOMBSTONE)
    );
    assert_eq!(rows[1].2, "RecordDeleted");
    assert!(records(&db).is_empty());
}

#[test]
fn a_refused_put_rolls_back_with_its_request() {
    let (_temp, mut db) = store();
    {
        let tx = db.transaction().unwrap();
        let log = HostLog::writing(&tx, passing(), body);
        let provider = StorageCaps::new(&log, AT);
        assert_eq!(put(&provider, FLOW, "k", b"v"), Ok(()));
    }
    let tx = db.transaction().unwrap();
    let log = HostLog::reading(&tx);
    let provider = StorageCaps::new(&log, AT);
    assert_eq!(get(&provider, FLOW, "k"), Ok(None));
    assert!(logged(&tx).is_empty());
    assert_eq!(revision(&tx), 0);
}

#[test]
fn a_put_inside_a_served_call_commits_in_the_calls_transaction() {
    let (_temp, mut db) = store();
    {
        let tx = db.transaction().unwrap();
        let log = HostLog::writing(&tx, passing(), body);
        let entry = log.with(|appender| appender.append(&entry_event()));
        assert!(entry.is_ok(), "{entry:?}");
        let provider = StorageCaps::new(&log, AT);
        assert_eq!(put(&provider, FLOW, "run/1", b"s"), Ok(()));
        let rows = logged(&tx);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0].1, rows[1].1,
            "the entry and the put share one revision"
        );
    }
    let tx = db.transaction().unwrap();
    assert!(logged(&tx).is_empty(), "both writes roll back together");
    assert_eq!(revision(&tx), 0);
}

#[test]
fn two_puts_in_one_request_log_at_one_revision() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        let provider = StorageCaps::new(&log, AT);
        assert_eq!(put(&provider, FLOW, "a", b"1"), Ok(()));
        assert_eq!(put(&provider, OTHER, "b", b"2"), Ok(()));
        assert!(log.is_open());
        assert!(log.healthy().is_ok());
    }
    tx.commit().unwrap();
    let revisions: Vec<i64> = logged(&db).into_iter().map(|row| row.1).collect();
    assert_eq!(revisions, vec![1, 1]);
    assert_eq!(revision(&db), 1);
    assert_eq!(cursors(&db), vec![1]);
}

#[test]
fn put_from_a_read_only_entry_is_storage_read_only() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::reading(&tx);
    let provider = StorageCaps::new(&log, AT);
    assert_eq!(
        put(&provider, FLOW, "k", &[1]),
        Err(rejected("storage_read_only"))
    );
    assert_eq!(
        remove(&provider, FLOW, "k"),
        Err(rejected("storage_read_only"))
    );
    assert_eq!(get(&provider, FLOW, "k"), Ok(None));
    assert!(keys(&provider, FLOW, None).unwrap().keys.is_empty());
    assert!(!log.is_open());
    assert!(logged(&tx).is_empty(), "nothing is appended");
    assert_eq!(revision(&tx), 0);
}

#[test]
fn keys_pages_64_after_the_cursor() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    let provider = StorageCaps::new(&log, AT);
    for n in 0..130 {
        assert_eq!(
            put(&provider, FLOW, &format!("k{n:03}"), &[1]),
            Ok(()),
            "key {n}"
        );
    }
    let first = keys(&provider, FLOW, None).unwrap();
    assert_eq!(
        (first.keys.len(), first.keys[0].as_str(), first.more),
        (64, "k000", true)
    );
    let second = keys(&provider, FLOW, first.keys.last().map(String::as_str)).unwrap();
    assert_eq!(
        (second.keys.len(), second.keys[0].as_str(), second.more),
        (64, "k064", true)
    );
    let last = keys(&provider, FLOW, second.keys.last().map(String::as_str)).unwrap();
    assert_eq!(last.keys, vec!["k128".to_owned(), "k129".to_owned()]);
    assert!(!last.more);
}

#[test]
fn storage_without_the_grant_is_refused() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    let provider = StorageCaps::new(&log, AT);
    assert_eq!(put(&provider, FLOW, "k", b"flow"), Ok(()));
    let read = get(&provider, BARE, "k");
    assert!(matches!(read, Err(Refusal::NotGranted { .. })), "{read:?}");
    let wrote = put(&provider, BARE, "k", b"bare");
    assert!(
        matches!(wrote, Err(Refusal::NotGranted { .. })),
        "{wrote:?}"
    );
    assert_eq!(get(&provider, FLOW, "k"), Ok(Some(b"flow".to_vec())));
}

#[test]
fn a_read_moves_no_revision() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        let provider = StorageCaps::new(&log, AT);
        assert_eq!(get(&provider, FLOW, "k"), Ok(None));
        let page = keys(&provider, FLOW, None).unwrap();
        assert_eq!((page.keys.len(), page.more), (0, false));
        assert!(!log.is_open(), "a read opens no appender");
    }
    tx.commit().unwrap();
    assert_eq!(revision(&db), 0);
    assert!(cursors(&db).is_empty());
    assert!(logged(&db).is_empty());
}

#[test]
fn a_refusing_fence_commits_nothing() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, refusing(), body);
        let provider = StorageCaps::new(&log, AT);
        assert_eq!(put(&provider, FLOW, "k", b"v"), Err(failed(FENCED)));
        assert!(!log.is_open());
        assert!(log.healthy().is_ok());
    }
    tx.commit().unwrap();
    assert_eq!(revision(&db), 0);
    assert!(cursors(&db).is_empty());
    assert!(logged(&db).is_empty());
    assert!(records(&db).is_empty());
}

#[test]
fn a_put_whose_projection_is_fenced_leaves_the_transaction_as_it_was() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, refusing_check(1), body);
        let provider = StorageCaps::new(&log, AT);
        assert_eq!(put(&provider, FLOW, "k", b"v"), Err(failed(FENCED)));
        assert!(
            log.healthy().is_ok(),
            "a refused write keeps the log usable"
        );
    }
    tx.commit().unwrap();
    assert_eq!(revision(&db), 0);
    assert!(cursors(&db).is_empty());
    assert!(logged(&db).is_empty(), "no RecordPut without its row");
    assert!(records(&db).is_empty());
}

#[test]
fn a_refused_first_put_leaves_no_appender_and_the_next_put_logs_at_the_next_revision() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, refusing_check(1), body);
        let provider = StorageCaps::new(&log, AT);
        assert_eq!(put(&provider, FLOW, "a", b"1"), Err(failed(FENCED)));
        assert!(!log.is_open(), "the refused write's appender is forgotten");
        assert_eq!(put(&provider, FLOW, "b", b"2"), Ok(()));
        assert!(log.is_open());
        assert!(log.healthy().is_ok());
    }
    tx.commit().unwrap();
    let rows = logged(&db);
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].1, rows[0].2.as_str()), (1, "RecordPut"));
    assert_eq!(revision(&db), 1);
    assert_eq!(cursors(&db), vec![1]);
    assert_eq!(
        records(&db),
        vec![(FLOW.to_owned(), "b".to_owned(), b"2".to_vec())]
    );
}

#[test]
fn a_served_put_lands_in_the_serving_plugins_namespace() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        let provider = StorageCaps::new(&log, AT);
        let grants = Grants::new_serving(
            &[(ASKER, Tier::T1, RESUME), (FLOW, Tier::T1, STORE)],
            &[("workflow", FLOW)],
            &PERMISSIONS,
        )
        .expect("the served row grants build");
        let refusals = HostRefusals::new();
        let gateway = Gateway::new(&grants, &refusals, &AllOn);
        let providers = Providers {
            storage: &provider,
            ..Providers::NONE
        };
        let served = Served {
            workflow: &ServedPut,
            ..Served::NONE
        };
        let host = Bound::serving(gateway.bind(ASKER), &providers, &served);
        assert_eq!(workflow::resume(&host), Ok(1));
    }
    tx.commit().unwrap();
    assert_eq!(
        records(&db),
        vec![(FLOW.to_owned(), "served".to_owned(), b"by flow".to_vec())]
    );
}

#[test]
fn exactly_64_keys_is_one_page_without_more() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    let provider = StorageCaps::new(&log, AT);
    for n in 0..64 {
        assert_eq!(
            put(&provider, FLOW, &format!("k{n:02}"), &[1]),
            Ok(()),
            "key {n}"
        );
    }
    let whole = keys(&provider, FLOW, None).unwrap();
    assert_eq!((whole.keys.len(), whole.more), (64, false));
    assert_eq!(put(&provider, FLOW, "k64", &[1]), Ok(()));
    let first = keys(&provider, FLOW, None).unwrap();
    assert_eq!((first.keys.len(), first.more), (64, true));
    let rest = keys(&provider, FLOW, first.keys.last().map(String::as_str)).unwrap();
    assert_eq!((rest.keys, rest.more), (vec!["k64".to_owned()], false));
}

#[test]
fn a_key_with_a_control_char_or_over_256_bytes_is_namespace_key_bounds() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    let provider = StorageCaps::new(&log, AT);
    let bounds: Result<(), Refusal> = Err(rejected("namespace_key_bounds"));
    let long = "k".repeat(namespace::KEY_BYTES_MAX + 1);
    for key in ["", "a\u{7}b", long.as_str()] {
        assert_eq!(
            put(&provider, FLOW, key, &[1]),
            bounds.clone(),
            "put {key:?}"
        );
        assert_eq!(
            get(&provider, FLOW, key),
            bounds.clone().map(|()| None),
            "get {key:?}"
        );
        assert_eq!(
            remove(&provider, FLOW, key),
            bounds.clone().map(|()| false),
            "remove {key:?}"
        );
        let page = keys(&provider, FLOW, Some(key)).map(|page| page.keys);
        assert_eq!(
            page,
            bounds.clone().map(|()| Vec::new()),
            "keys after {key:?}"
        );
    }
}

#[test]
fn a_host_written_log_replays_to_the_same_records() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        let provider = StorageCaps::new(&log, AT);
        assert_eq!(put(&provider, FLOW, "a", b"1"), Ok(()));
        assert_eq!(put(&provider, FLOW, "b", b"2"), Ok(()));
        assert_eq!(put(&provider, OTHER, "a", b"3"), Ok(()));
        assert_eq!(put(&provider, FLOW, "a", b"4"), Ok(()));
        assert_eq!(remove(&provider, FLOW, "b"), Ok(true));
    }
    tx.commit().unwrap();
    let live = records(&db);
    assert_eq!(
        live,
        vec![
            (FLOW.to_owned(), "a".to_owned(), b"4".to_vec()),
            (OTHER.to_owned(), "a".to_owned(), b"3".to_vec()),
        ]
    );
    let tx = db.transaction().unwrap();
    tx.execute("DELETE FROM plugin_records", []).unwrap();
    let replayed = replay(&tx, PLUGINS, 0, known, |event| namespace::apply(&tx, event));
    assert!(replayed.is_ok(), "{replayed:?}");
    assert_eq!(records(&tx), live);
}

#[test]
fn events_read_stays_absent() {
    assert_eq!(
        events::Provide::read(&Absent, FLOW, 0, Vec::new()),
        Err(failed("cap_provider_absent"))
    );
}

#[test]
#[should_panic(expected = "the namespace list keeps its limit")]
fn a_listed_page_over_65_keys_panics() {
    page(vec!["k".to_owned(); sdk::LIST_ITEMS_MAX + 2]);
}

#[test]
#[should_panic(expected = "the state stands at the log's revision")]
fn a_state_off_the_log_revision_panics() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let _off = at_revision(&tx, 1);
}

#[test]
fn an_autocommit_transaction_poisons_the_log_before_any_savepoint() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    tx.execute_batch("COMMIT").unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    let provider = StorageCaps::new(&log, AT);
    assert_eq!(
        put(&provider, FLOW, "k", b"v"),
        Err(failed("host_log_poisoned"))
    );
    assert_eq!(
        log.healthy(),
        Err(StorageError("host_log_poisoned".to_owned()))
    );
    assert!(tx.is_autocommit(), "no savepoint opened a transaction");
    assert!(logged(&tx).is_empty());
    assert_eq!(revision(&tx), 0);
}

#[test]
fn a_savepoint_that_cannot_close_poisons_the_log() {
    let (_temp, mut db) = store();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    let closed = log.with(|_| {
        tx.execute_batch("RELEASE plugin_storage")
            .map_err(|failed| StorageError(failed.to_string()))
    });
    assert_eq!(closed, Err(StorageError("host_log_poisoned".to_owned())));
    assert_eq!(
        log.healthy(),
        Err(StorageError("host_log_poisoned".to_owned()))
    );
    let provider = StorageCaps::new(&log, AT);
    assert_eq!(
        put(&provider, FLOW, "k", b"v"),
        Err(failed("host_log_poisoned"))
    );
}
