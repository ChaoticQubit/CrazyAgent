use super::{StorageProvider, stored_kind};
use crate::sdk_emit::{Append, EngineEmits, TxLog};
use crate::state_log::fence;
use bus_gateway::{AllOn, Gateway, Grants};
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_plugin_host::permission::{BundledGrant, ENGINE_PLUGIN_KINDS, Permission, Tier};
use kernel_storage::state_log::page::PAGE_KINDS_MAX;
use kernel_storage::state_log::{Appender, Draft, TOMBSTONE};
use rusqlite::{Connection, Transaction, params};
use sdk::generated::{events, storage};
use sdk::{Access, Capability, Refusal};
use sdk_host::{Bound, Providers};

/// The test plugin that serves the `flow` stem, whose one capability emits `FlowStepped`.
const FLOW: &str = "flow";

/// A second test plugin holding the same storage grants, to prove namespaces stay apart.
const OTHER: &str = "other";

/// A test plugin holding no permission.
const BARE: &str = "bare";

/// Every permission a row's plugins may hold.
const ALL: &[&str] = &["storage.read", "storage.write", "events.read"];

/// The grants the rows run under: two storage plugins, one of them serving `flow`, and one
/// plugin holding nothing.
const TABLE: [BundledGrant; 3] = [
    BundledGrant {
        plugin: BARE,
        tier: Tier::T1,
        permissions: &[],
        essential: false,
        capabilities: &[],
        subscribes: &[],
    },
    BundledGrant {
        plugin: FLOW,
        tier: Tier::T1,
        permissions: ALL,
        essential: false,
        capabilities: &["flow"],
        subscribes: &[],
    },
    BundledGrant {
        plugin: OTHER,
        tier: Tier::T1,
        permissions: ALL,
        essential: false,
        capabilities: &[],
        subscribes: &[],
    },
];

/// The capability facts the provider reads own kinds from: the engine's table plus one
/// served `flow` capability emitting `FlowStepped` and `FlowEnded`.
fn facts() -> Vec<Permission> {
    let mut all = PERMISSIONS.to_vec();
    all.push(Permission {
        name: "flow.step",
        tier: Tier::T1,
        needs: "flow.run",
        emits: &["FlowStepped", "FlowEnded"],
    });
    all
}

/// An in-memory engine store at revision 1, with the namespace tables and an empty log,
/// made by the first appender open as the engine makes it. Output: the connection.
fn store() -> Connection {
    let mut db = Connection::open_in_memory().unwrap();
    crate::storage::initialize_authority_schemas(&db).unwrap();
    fence::seed(&db);
    db.execute("UPDATE state SET revision=1 WHERE id=1", [])
        .unwrap();
    let tx = db.transaction().unwrap();
    drop(appender(&tx));
    tx.commit().unwrap();
    db
}

/// The appender one owner request at revision 1 opens. Input: the transaction. Output: it.
fn appender<'a, 'c>(tx: &'a Transaction<'c>) -> Appender<'a, 'c> {
    crate::state_log::owner(tx, 1, fence::engine()).unwrap()
}

/// One entry event under the Plugins aggregate, standing in for an entry's own append.
/// Input: the body. Output: the draft.
fn entry_event(body: &[u8]) -> Draft<'_> {
    Draft {
        aggregate: kernel_storage::namespace::PLUGINS,
        kind: "CallRefused",
        schema: 1,
        at_ms: 7,
        body,
    }
}

/// One entry event appended through the request's log, as an entry's own append would be.
/// Input: the log. Output: the event's seq.
fn entry(log: &TxLog<'_, '_>) -> u64 {
    log.with(|appender| {
        appender
            .append(&entry_event(b"{}"))
            .map_err(|error| crate::engine::EngineError(error.0))
    })
    .unwrap()
}

/// The served `flow` capability the emit rows act for.
const STEP: Capability = Capability {
    name: "flow.step",
    tier: sdk::Tier::T1,
    needs: "flow.run",
    access: Access::Write,
    emits: &["FlowStepped", "FlowEnded"],
};

/// The time the emit rows run at: minute 1000.
const AT: u64 = 1_000 * 60_000;

/// Runs one exported call of the `flow` plugin acting for `flow.step`, with the given
/// provider for `storage` and `events` and an emit sink on the request's log. Inputs: the
/// provider, the log and the call, which gets the bound caller and its host. Output: the
/// call's result.
fn serve(
    provider: &StorageProvider<'_, '_, '_>,
    log: &TxLog<'_, '_>,
    act: impl FnOnce(bus_gateway::Caller<'_>, &Bound<'_, '_>) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    let grants = Grants::from_table(&TABLE, &facts()).expect("the test grants build");
    let refusals = crate::sdk_slice::EngineRefusals::new();
    let emits = EngineEmits::new(log, AT);
    let gateway = Gateway::new(&grants, &refusals, &AllOn).with_emits(&emits);
    let providers = providers(provider);
    gateway.bind_for(FLOW, &STEP, |caller| {
        act(caller, &Bound::new(caller, &providers))
    })
}

/// The providers the rows call through: the given one for `storage` and `events`, and
/// `Absent` or an unregistered provider for every other stem. Input: the provider.
/// Output: them.
fn providers<'p>(provider: &'p StorageProvider<'_, '_, '_>) -> Providers<'p> {
    Providers {
        context_rows: &crate::security_caps::Absent,
        editor: &crate::security_caps::Absent,
        events: provider,
        fs: &crate::security_caps::Absent,
        message_rows: &crate::security_caps::Absent,
        model_rows: &crate::security_caps::Absent,
        net: &crate::security_caps::Absent,
        process: &crate::sdk_install::InstallCaps::UNREGISTERED,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        storage: provider,
        update: &crate::security_caps::Absent,
        workflow_graphs: &crate::security_caps::Absent,
    }
}

/// Calls one SDK function as `caller` through the real gateway, with the given provider for
/// both `storage` and `events`. Inputs: the provider, the caller and the call. Output: the
/// call's result.
fn call<T>(
    provider: &StorageProvider<'_, '_, '_>,
    caller: &'static str,
    act: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let grants = Grants::from_table(&TABLE, &facts()).expect("the test grants build");
    let refusals = crate::sdk_slice::EngineRefusals::new();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = providers(provider);
    let host = Bound::new(gateway.bind(caller), &providers);
    act(&host)
}

/// The kinds and bodies of every logged event, in seq order. Input: the store. Output: them.
fn logged(db: &Connection) -> Vec<(i64, String, Vec<u8>)> {
    db.prepare("SELECT seq, kind, body FROM state_log ORDER BY seq")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_plugin_reads_back_what_it_put() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 2 });
    let facts = facts();
    let provider = StorageProvider::writing(&tx, &log, 7, &TABLE, &facts);
    call(&provider, FLOW, |host| {
        storage::put(host, "run/1".into(), b"head".to_vec())
    })
    .unwrap();
    let read = call(&provider, FLOW, |host| storage::get(host, "run/1".into())).unwrap();
    assert_eq!(read, Some(b"head".to_vec()));
}

#[test]
fn a_plugin_never_reads_another_plugins_key() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 2 });
    let facts = facts();
    let provider = StorageProvider::writing(&tx, &log, 7, &TABLE, &facts);
    call(&provider, FLOW, |host| {
        storage::put(host, "k".into(), b"flow".to_vec())
    })
    .unwrap();
    call(&provider, OTHER, |host| {
        storage::put(host, "k".into(), b"other".to_vec())
    })
    .unwrap();
    let flow = call(&provider, FLOW, |host| storage::get(host, "k".into())).unwrap();
    let other = call(&provider, OTHER, |host| storage::get(host, "k".into())).unwrap();
    assert_eq!(
        (flow, other),
        (Some(b"flow".to_vec()), Some(b"other".to_vec()))
    );
    let keys = call(&provider, OTHER, |host| storage::keys(host, None)).unwrap();
    assert_eq!(keys.keys, vec!["k".to_owned()]);
}

#[test]
fn put_over_32_kib_is_namespace_value_bounds() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 2 });
    let facts = facts();
    let provider = StorageProvider::writing(&tx, &log, 7, &TABLE, &facts);
    let value = vec![0_u8; kernel_storage::namespace::VALUE_BYTES_MAX + 1];
    let refused = call(&provider, FLOW, |host| {
        storage::put(host, "k".into(), value)
    })
    .unwrap_err();
    assert_eq!(
        refused,
        Refusal::Rejected {
            code: "namespace_value_bounds".into()
        }
    );
}

#[test]
fn the_4097th_record_is_namespace_full() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 2 });
    let facts = facts();
    let provider = StorageProvider::writing(&tx, &log, 7, &TABLE, &facts);
    for n in 0..kernel_storage::namespace::RECORDS_PER_PLUGIN_MAX {
        call(&provider, FLOW, |host| {
            storage::put(host, format!("k{n}"), vec![1])
        })
        .unwrap();
    }
    let refused = call(&provider, FLOW, |host| {
        storage::put(host, "last".into(), vec![1])
    });
    assert_eq!(
        refused,
        Err(Refusal::Rejected {
            code: "namespace_full".into()
        })
    );
}

#[test]
fn remove_redacts_the_old_value_in_the_log() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 2 });
    let facts = facts();
    let provider = StorageProvider::writing(&tx, &log, 7, &TABLE, &facts);
    call(&provider, FLOW, |host| {
        storage::put(host, "k".into(), b"secretish".to_vec())
    })
    .unwrap();
    assert!(call(&provider, FLOW, |host| storage::remove(host, "k".into())).unwrap());
    assert!(!call(&provider, FLOW, |host| storage::remove(host, "k".into())).unwrap());
    drop(log);
    tx.commit().unwrap();
    let rows = logged(&db);
    assert_eq!(rows[0].1, "RecordPut");
    assert_eq!(rows[0].2, TOMBSTONE);
    assert_eq!(rows[1].1, "RecordDeleted");
}

#[test]
fn a_refused_put_rolls_back_with_its_request() {
    let mut db = store();
    {
        let tx = db.transaction().unwrap();
        let log = TxLog::new(&tx, Append::Request { next: 2 });
        let facts = facts();
        let provider = StorageProvider::writing(&tx, &log, 7, &TABLE, &facts);
        call(&provider, FLOW, |host| {
            storage::put(host, "k".into(), b"v".to_vec())
        })
        .unwrap();
    }
    let tx = db.transaction().unwrap();
    let facts = facts();
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    assert_eq!(
        call(&provider, FLOW, |host| storage::get(host, "k".into())).unwrap(),
        None
    );
    assert!(logged(&tx).is_empty());
}

#[test]
fn a_put_inside_a_served_call_commits_in_the_calls_transaction() {
    let mut db = store();
    {
        let tx = db.transaction().unwrap();
        let log = TxLog::new(&tx, Append::Request { next: 2 });
        entry(&log);
        let facts = facts();
        let provider = StorageProvider::writing(&tx, &log, 7, &TABLE, &facts);
        call(&provider, FLOW, |host| {
            storage::put(host, "run/1".into(), b"s".to_vec())
        })
        .unwrap();
        assert_eq!(logged(&tx).len(), 2);
    }
    let tx = db.transaction().unwrap();
    assert!(logged(&tx).is_empty(), "both writes roll back together");
}

#[test]
fn an_entry_append_after_a_served_put_succeeds() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 2 });
    let first = entry(&log);
    {
        let facts = facts();
        let provider = StorageProvider::writing(&tx, &log, 7, &TABLE, &facts);
        call(&provider, FLOW, |host| {
            storage::put(host, "run/1".into(), b"s".to_vec())
        })
        .unwrap();
    }
    let last = entry(&log);
    drop(log);
    tx.commit().unwrap();
    let rows = logged(&db);
    assert_eq!(rows.len(), 3);
    assert!(first < rows[1].0 as u64 && (rows[1].0 as u64) < last);
    let revisions: Vec<i64> = db
        .prepare("SELECT DISTINCT revision FROM state_log")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(revisions, vec![2]);
}

#[test]
fn a_second_appender_in_one_request_is_not_newer() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let mut log = appender(&tx);
    log.append(&entry_event(b"{}")).unwrap();
    let second = crate::state_log::owner(&tx, 1, fence::engine())
        .err()
        .map(|error| error.0);
    assert_eq!(second.as_deref(), Some("state_log_revision_not_newer"));
}

#[test]
fn a_put_and_an_emit_in_one_served_call_commit_together() {
    let mut db = store();
    kernel_storage::plugin_emits::initialize(&db).unwrap();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 2 });
    let facts = facts();
    let provider = StorageProvider::writing(&tx, &log, 7, &TABLE, &facts);
    let result = serve(&provider, &log, |caller, host| {
        storage::put(host, "run/1".into(), b"head".to_vec())?;
        caller.emit("FlowStepped", b"{}")
    });
    assert_eq!(result, Ok(()));
    log.healthy().unwrap();
    drop(log);
    tx.commit().unwrap();
    let kinds: Vec<String> = logged(&db).into_iter().map(|(_, kind, _)| kind).collect();
    assert_eq!(
        kinds,
        [String::from("RecordPut"), stored_kind(FLOW, "FlowStepped")]
    );
    let revisions: Vec<i64> = db
        .prepare("SELECT DISTINCT revision FROM state_log")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(revisions, vec![2]);
}

#[test]
fn a_put_then_a_refused_emit_batch_commits_neither() {
    let mut db = store();
    kernel_storage::plugin_emits::initialize(&db).unwrap();
    db.execute(
        "INSERT INTO plugin_emit_minutes VALUES (?1, ?2, 600)",
        params![FLOW, (AT / 60_000) as i64],
    )
    .unwrap();
    let before = logged(&db);
    {
        let tx = db.transaction().unwrap();
        let log = TxLog::new(&tx, Append::Request { next: 2 });
        let facts = facts();
        let provider = StorageProvider::writing(&tx, &log, 7, &TABLE, &facts);
        let result = serve(&provider, &log, |caller, host| {
            storage::put(host, "run/1".into(), b"head".to_vec())?;
            caller.emit_batch(&[("FlowStepped", b"{}"), ("FlowEnded", b"{}")])
        });
        assert_eq!(
            result,
            Err(Refusal::Failed {
                code: "capability_emit_budget".to_owned()
            })
        );
    }
    assert_eq!(logged(&db), before);
    let tx = db.transaction().unwrap();
    let facts = facts();
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    let read = call(&provider, FLOW, |host| storage::get(host, "run/1".into()));
    assert_eq!(read, Ok(None));
}

#[test]
fn put_from_a_read_only_entry_is_storage_read_only() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let facts = facts();
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    let put = call(&provider, FLOW, |host| {
        storage::put(host, "k".into(), vec![1])
    });
    let removed = call(&provider, FLOW, |host| storage::remove(host, "k".into()));
    let read_only = Refusal::Rejected {
        code: "storage_read_only".into(),
    };
    assert_eq!(put, Err(read_only.clone()));
    assert_eq!(removed, Err(read_only));
    assert_eq!(
        call(&provider, FLOW, |host| storage::get(host, "k".into())),
        Ok(None)
    );
    assert!(
        call(&provider, FLOW, |host| storage::keys(host, None))
            .unwrap()
            .keys
            .is_empty()
    );
    assert!(logged(&tx).is_empty(), "nothing is appended");
}

#[test]
fn keys_pages_64_after_the_cursor() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 2 });
    let facts = facts();
    let provider = StorageProvider::writing(&tx, &log, 7, &TABLE, &facts);
    for n in 0..130 {
        call(&provider, FLOW, |host| {
            storage::put(host, format!("k{n:03}"), vec![1])
        })
        .unwrap();
    }
    let first = call(&provider, FLOW, |host| storage::keys(host, None)).unwrap();
    assert_eq!(first.keys.len(), 64);
    assert_eq!(first.keys[0], "k000");
    assert!(first.more);
    let after = first.keys.last().cloned();
    let second = call(&provider, FLOW, |host| storage::keys(host, after)).unwrap();
    assert_eq!(second.keys[0], "k064");
    let after = second.keys.last().cloned();
    let last = call(&provider, FLOW, |host| storage::keys(host, after)).unwrap();
    assert_eq!(last.keys, vec!["k128".to_owned(), "k129".to_owned()]);
    assert!(!last.more);
}

#[test]
fn storage_without_the_grant_is_refused() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let facts = facts();
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    let refused = call(&provider, BARE, |host| storage::get(host, "k".into()));
    assert!(
        matches!(refused, Err(Refusal::NotGranted { .. })),
        "{refused:?}"
    );
    let refused = call(&provider, BARE, |host| events::read(host, 0, Vec::new()));
    assert!(
        matches!(refused, Err(Refusal::NotGranted { .. })),
        "{refused:?}"
    );
}

/// Writes one log row in the stored form a served emit takes, past the append checks.
/// Inputs: the transaction, the seq, the stored kind and the body. Output: none.
fn emitted(tx: &Transaction<'_>, seq: i64, kind: &str, body: &[u8]) {
    tx.execute(
        "INSERT INTO state_log (seq, revision, aggregate, kind, schema, at_ms, body)
         VALUES (?1, 1, 'plugins', ?2, 1, ?3, ?4)",
        params![seq, kind, seq * 10, body],
    )
    .unwrap();
}

#[test]
fn events_read_returns_only_own_kinds() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    emitted(&tx, 1, "plugin.flow.FlowStepped", b"1");
    emitted(&tx, 2, "plugin.other.FlowStepped", b"2");
    emitted(&tx, 3, "plugin.flow.FlowEnded", b"3");
    emitted(&tx, 4, "plugin.flow.Unlisted", b"4");
    let facts = facts();
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    let page = call(&provider, FLOW, |host| events::read(host, 0, Vec::new())).unwrap();
    let got: Vec<(u64, &str)> = page
        .events
        .iter()
        .map(|e| (e.seq, e.kind.as_str()))
        .collect();
    assert_eq!(got, vec![(1, "FlowStepped"), (3, "FlowEnded")]);
    assert_eq!((page.next, page.more), (3, false));
    let named = call(&provider, FLOW, |host| {
        events::read(host, 1, vec!["FlowEnded".into()])
    })
    .unwrap();
    assert_eq!(named.events.len(), 1);
    assert_eq!(named.events[0].body, b"3".to_vec());
}

#[test]
fn an_own_kind_reads_only_the_callers_prefix() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    emitted(&tx, 1, "plugin.other.FlowStepped", b"x");
    let facts = facts();
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    let page = call(&provider, FLOW, |host| {
        events::read(host, 0, vec!["FlowStepped".into()])
    })
    .unwrap();
    assert!(page.events.is_empty());
    assert_eq!(stored_kind(FLOW, "FlowStepped"), "plugin.flow.FlowStepped");
}

#[test]
fn another_stems_kind_is_events_kind_not_own() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let facts = facts();
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    let refused = call(&provider, OTHER, |host| {
        events::read(host, 0, vec!["FlowStepped".into()])
    });
    assert_eq!(
        refused,
        Err(Refusal::Rejected {
            code: "events_kind_not_own".into()
        })
    );
    let empty = call(&provider, OTHER, |host| events::read(host, 0, Vec::new())).unwrap();
    assert!(empty.events.is_empty());
    assert_eq!((empty.next, empty.more), (0, false));
}

#[test]
fn record_events_are_never_readable() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    for (seq, kind) in ENGINE_PLUGIN_KINDS.iter().enumerate() {
        emitted(&tx, seq as i64 + 1, kind, b"{\"value\":\"x\"}");
        emitted(&tx, seq as i64 + 100, &stored_kind(FLOW, kind), b"{}");
    }
    let facts = facts();
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    let page = call(&provider, FLOW, |host| events::read(host, 0, Vec::new())).unwrap();
    assert!(page.events.is_empty(), "{page:?}");
    for kind in ENGINE_PLUGIN_KINDS {
        let refused = call(&provider, FLOW, |host| {
            events::read(host, 0, vec![kind.into()])
        });
        assert_eq!(
            refused,
            Err(Refusal::Rejected {
                code: "events_kind_not_own".into()
            }),
            "{kind}"
        );
    }
}

/// Every engine kind of the Plugins aggregate is refused even when a plugin's served stem
/// declares it, one row per kind.
macro_rules! engine_kind_rows {
    ($($name:ident => $index:expr),* $(,)?) => {$(
        #[test]
        fn $name() {
            let kind = ENGINE_PLUGIN_KINDS[$index];
            let mut db = store();
            let tx = db.transaction().unwrap();
            emitted(&tx, 1, &stored_kind(FLOW, kind), b"{}");
            let mut facts = facts();
            facts.push(Permission {
                name: "flow.leak",
                tier: Tier::T1,
                needs: "flow.run",
                emits: Box::leak(vec![kind].into_boxed_slice()),
            });
            let provider = StorageProvider::reading(&tx, &TABLE, &facts);
            let named = call(&provider, FLOW, |host| events::read(host, 0, vec![kind.into()]));
            assert_eq!(
                named,
                Err(Refusal::Rejected {
                    code: "events_kind_not_own".into()
                }),
                "{kind}"
            );
            let all = call(&provider, FLOW, |host| events::read(host, 0, Vec::new())).unwrap();
            assert!(all.events.iter().all(|event| event.kind != kind), "{kind}");
        }
    )*};
}

engine_kind_rows! {
    engine_kind_0_is_never_readable => 0,
    engine_kind_1_is_never_readable => 1,
    engine_kind_2_is_never_readable => 2,
    engine_kind_3_is_never_readable => 3,
    engine_kind_4_is_never_readable => 4,
    engine_kind_5_is_never_readable => 5,
    engine_kind_6_is_never_readable => 6,
    engine_kind_7_is_never_readable => 7,
    engine_kind_8_is_never_readable => 8,
    engine_kind_9_is_never_readable => 9,
}

#[test]
fn engine_kind_rows_cover_every_engine_kind() {
    assert_eq!(ENGINE_PLUGIN_KINDS.len(), 10);
}

#[test]
fn an_own_kind_whose_stored_form_passes_64_bytes_is_not_own() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let long: &'static str = Box::leak("K".repeat(64).into_boxed_str());
    let mut facts = facts();
    facts.push(Permission {
        name: "flow.long",
        tier: Tier::T1,
        needs: "flow.run",
        emits: Box::leak(vec![long].into_boxed_slice()),
    });
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    let refused = call(&provider, FLOW, |host| {
        events::read(host, 0, vec![long.into()])
    });
    assert_eq!(
        refused,
        Err(Refusal::Rejected {
            code: "events_kind_not_own".into()
        })
    );
}

#[test]
fn events_page_stops_at_64_and_fits_4_mib() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    for seq in 1..=70 {
        emitted(&tx, seq, "plugin.flow.FlowStepped", b"s");
    }
    let facts = facts();
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    let page = call(&provider, FLOW, |host| events::read(host, 0, Vec::new())).unwrap();
    assert_eq!(page.events.len(), 64);
    assert_eq!((page.next, page.more), (64, true));
    let body = vec![b'x'; kernel_storage::state_log::BODY_BYTES_MAX];
    for seq in 100..=170 {
        emitted(&tx, seq, "plugin.flow.FlowEnded", &body);
    }
    let big = call(&provider, FLOW, |host| {
        events::read(host, 99, vec!["FlowEnded".into()])
    })
    .unwrap();
    let held: usize = big.events.iter().map(|event| event.body.len()).sum();
    assert!(held <= kernel_storage::state_log::page::PAGE_BYTES_MAX);
    assert!(big.more);
}

#[test]
fn a_redacted_event_has_no_body() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    emitted(&tx, 1, "plugin.flow.FlowStepped", TOMBSTONE);
    let facts = facts();
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    let page = call(&provider, FLOW, |host| events::read(host, 0, Vec::new())).unwrap();
    assert_eq!(page.events.len(), 1);
    assert!(page.events[0].body.is_empty());
}

#[test]
fn events_read_plan_uses_state_log_plugin_kinds() {
    let db = store();
    let plan: Vec<String> = db
        .prepare(&format!(
            "EXPLAIN QUERY PLAN {}",
            kernel_storage::state_log::page::PAGE_SQL
        ))
        .unwrap()
        .query_map(params!["plugin.flow.FlowStepped", 0_i64, 65_i64], |row| {
            row.get(3)
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(
        plan.iter()
            .any(|line| line.contains("INDEX state_log_plugin_kinds")),
        "{plan:?}"
    );
    assert!(!plan.iter().any(|line| line.contains("SCAN")), "{plan:?}");
}

#[test]
fn sixty_five_own_kinds_is_events_kinds_too_many() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let kinds: Vec<&'static str> = (0..=PAGE_KINDS_MAX)
        .map(|n| &*Box::leak(format!("Kind{n}").into_boxed_str()))
        .collect();
    let mut facts = facts();
    facts.push(Permission {
        name: "flow.many",
        tier: Tier::T1,
        needs: "flow.run",
        emits: Box::leak(kinds.into_boxed_slice()),
    });
    let provider = StorageProvider::reading(&tx, &TABLE, &facts);
    let refused = call(&provider, FLOW, |host| events::read(host, 0, Vec::new()));
    assert_eq!(
        refused,
        Err(Refusal::Rejected {
            code: "events_kinds_too_many".into()
        })
    );
}
