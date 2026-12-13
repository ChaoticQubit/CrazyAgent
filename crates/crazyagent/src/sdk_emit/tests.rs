use bus_gateway::{AllOn, Gateway, Grants, Refusals};
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_plugin_host::permission::{self, Permission};
use kernel_storage::state_log::Draft;
use rusqlite::Connection;
use sdk::{Access, Capability, Refusal, Tier};

use super::{Append, EngineEmits, PLUGIN_EVENT_SCHEMA, TxLog};
use crate::state_log::Aggregate;

/// The served capability the rows emit through.
const WRITE: Capability = Capability {
    name: "note.write",
    tier: Tier::T1,
    needs: "note.call",
    access: Access::Write,
    emits: &["NoteWritten", "NoteCleared"],
};

/// A hand-built capability declaring an engine-owned kind, as a bypass of capgen would.
const FORGED: Capability = Capability {
    name: "note.forge",
    tier: Tier::T1,
    needs: "note.call",
    access: Access::Write,
    emits: &["RecordPut"],
};

/// A served capability whose one kind, with the `note-p` id, is one byte over the 56 the
/// stored kind holds, so the gateway passes it and the log refuses it. It stays out of
/// [`TABLE`]: the grant table refuses at build any served capability whose kind is over,
/// and the gateway checks a call's kinds against the capability it serves, not the table.
const LONG: Capability = Capability {
    name: "note.long",
    tier: Tier::T1,
    needs: "note.call",
    access: Access::Write,
    emits: &[LONG_KIND],
};

/// A Kind of 51 letters: 57 bytes with `note-p`.
const LONG_KIND: &str = "KKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKKK";
const _: () = assert!(LONG_KIND.len() == 51);

/// The permission table of the write and forge capabilities above.
const TABLE: [Permission; 2] = [
    Permission {
        name: "note.write",
        tier: permission::Tier::T1,
        needs: "note.call",
        emits: &["NoteWritten", "NoteCleared"],
    },
    Permission {
        name: "note.forge",
        tier: permission::Tier::T1,
        needs: "note.call",
        emits: &["RecordPut"],
    },
];

/// The time the rows emit at: minute 1000.
const AT: u64 = 1_000 * 60_000;

/// A refusal sink that keeps nothing.
struct Silent;

impl Refusals for Silent {
    fn refused(&self, _: &'static str, _: &Capability, _: &Refusal) {}
}

/// The grant table: `note-p` serves the `note` stem.
fn grants() -> Grants {
    Grants::new_serving(
        &[
            ("caller-p", Tier::T1, &["note.call"]),
            ("note-p", Tier::T1, &["note.call"]),
        ],
        &[("note", "note-p")],
        &TABLE,
    )
    .expect("the table builds")
}

/// A hosted engine store at `state` revision 0 with the log, namespace and budget tables.
/// Output: the connection.
fn store() -> Connection {
    let db = crate::settings_log::tests::store();
    crate::state_log::initialize(&db).unwrap();
    db
}

/// Every log row as aggregate, kind, schema, revision and body, in seq order. Input: the
/// connection. Output: the rows, none when the store has no log yet.
fn logged(db: &Connection) -> Vec<(String, String, i64, i64, Vec<u8>)> {
    let exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='state_log')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    if !exists {
        return Vec::new();
    }
    db.prepare("SELECT aggregate, kind, schema, revision, body FROM state_log ORDER BY seq")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// The `state` revision, the `events` row count and the budget rows as minute and count.
/// Input: the connection. Output: the three.
fn counted(db: &Connection) -> (i64, i64, Vec<(i64, i64)>) {
    let revision = db
        .query_row("SELECT revision FROM state WHERE id=1", [], |row| {
            row.get(0)
        })
        .unwrap();
    let events = db
        .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
        .unwrap();
    let budget = db
        .prepare("SELECT minute, count FROM plugin_emit_minutes ORDER BY minute")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    (revision, events, budget)
}

/// Fills `note-p`'s budget minute of [`AT`] with a count. Inputs: the connection and the
/// count. Output: none.
fn spent(db: &Connection, count: i64) {
    db.execute(
        "INSERT INTO plugin_emit_minutes VALUES ('note-p', ?1, ?2)",
        rusqlite::params![(AT / 60_000) as i64, count],
    )
    .unwrap();
}

/// Runs one exported call bound for a capability on a gateway whose sink appends to the
/// log. Inputs: the log, the capability and the call. Output: the call's result.
fn call(
    log: &TxLog<'_, '_>,
    capability: &'static Capability,
    run: impl FnOnce(bus_gateway::Caller<'_>) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    call_at(log, AT, capability, run)
}

/// Runs one exported call as [`call`] does, its events at a given time. Inputs: the log,
/// the time, the capability and the call. Output: the call's result.
fn call_at(
    log: &TxLog<'_, '_>,
    at_ms: u64,
    capability: &'static Capability,
    run: impl FnOnce(bus_gateway::Caller<'_>) -> Result<(), Refusal>,
) -> Result<(), Refusal> {
    let grants = grants();
    let sink = EngineEmits::new(log, at_ms);
    let gateway = Gateway::new(&grants, &Silent, &AllOn).with_emits(&sink);
    gateway.bind_for("note-p", capability, run)
}

/// The `Failed` refusal of a code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Result<(), Refusal> {
    Err(Refusal::Failed {
        code: code.to_owned(),
    })
}

/// The one plugin row an emit of `NoteWritten` with `{}` stores at a revision. Input: the
/// revision. Output: the row.
fn note_row(revision: i64) -> (String, String, i64, i64, Vec<u8>) {
    (
        "plugins".to_owned(),
        "plugin.note-p.NoteWritten".to_owned(),
        i64::from(PLUGIN_EVENT_SCHEMA),
        revision,
        b"{}".to_vec(),
    )
}

#[test]
fn an_emit_inside_a_served_call_is_appended_under_plugins_in_the_request_transaction() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 1 });
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
        Ok(())
    );
    drop(log);
    tx.commit().unwrap();
    assert_eq!(logged(&db), [note_row(1)]);
    assert_eq!(counted(&db), (1, 0, vec![(1_000, 1)]));
}

#[test]
fn a_rolled_back_request_leaves_no_event_and_no_budget_count() {
    let mut db = store();
    let before = counted(&db);
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 1 });
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
        Ok(())
    );
    drop(log);
    drop(tx);
    assert!(logged(&db).is_empty());
    assert_eq!(counted(&db), before);
}

#[test]
fn an_emit_and_a_provider_write_in_one_served_call_roll_back_together() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 1 });
    let result = call(&log, &WRITE, |caller| {
        tx.execute("INSERT INTO projects VALUES ('p2','{}')", [])
            .unwrap();
        caller.emit("NoteWritten", b"{}")
    });
    assert_eq!(result, Ok(()));
    drop(log);
    drop(tx);
    let projects: i64 = db
        .query_row("SELECT COUNT(*) FROM projects", [], |row| row.get(0))
        .unwrap();
    assert_eq!(projects, 1);
    assert!(logged(&db).is_empty());
    assert_eq!(counted(&db).2, Vec::new());
}

#[test]
fn a_budget_refusal_returns_a_value_and_the_callers_transaction_still_commits_its_other_writes() {
    let mut db = store();
    spent(&db, 600);
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 1 });
    tx.execute("INSERT INTO projects VALUES ('p2','{}')", [])
        .unwrap();
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
        failed("capability_emit_budget")
    );
    drop(log);
    tx.commit().unwrap();
    let projects: i64 = db
        .query_row("SELECT COUNT(*) FROM projects", [], |row| row.get(0))
        .unwrap();
    assert_eq!(projects, 2);
    assert!(logged(&db).is_empty());
    assert_eq!(counted(&db), (0, 0, vec![(1_000, 600)]));
}

#[test]
fn an_emit_off_the_owner_path_appends_with_the_own_writer_fence() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Own);
    assert_eq!(
        call(&log, &WRITE, |caller| {
            caller.emit("NoteWritten", b"{}")?;
            caller.emit("NoteWritten", b"{}")
        }),
        Ok(())
    );
    drop(log);
    tx.commit().unwrap();
    assert_eq!(logged(&db), [note_row(1), note_row(1)]);
    assert_eq!(counted(&db), (1, 1, vec![(1_000, 2)]));
}

#[test]
fn an_off_owner_path_emit_through_own_refuses_an_engine_kind_and_an_over_budget_emit_before_any_append()
 {
    let mut db = store();
    spent(&db, 600);
    let before = counted(&db);
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Own);
    assert_eq!(
        call(&log, &FORGED, |caller| caller.emit("RecordPut", b"{}")),
        failed("capability_emit_engine_kind")
    );
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
        failed("capability_emit_budget")
    );
    drop(log);
    tx.commit().unwrap();
    assert!(logged(&db).is_empty());
    assert_eq!(counted(&db), before);
}

#[test]
fn a_batch_that_fits_the_budget_appends_all_in_order() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 1 });
    let events: [(&'static str, &[u8]); 3] = [
        ("NoteWritten", b"{}"),
        ("NoteCleared", b"{\"a\":1}"),
        ("NoteWritten", b"{}"),
    ];
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit_batch(&events)),
        Ok(())
    );
    drop(log);
    tx.commit().unwrap();
    let kinds: Vec<String> = logged(&db).into_iter().map(|row| row.1).collect();
    assert_eq!(
        kinds,
        [
            "plugin.note-p.NoteWritten",
            "plugin.note-p.NoteCleared",
            "plugin.note-p.NoteWritten"
        ]
    );
    assert_eq!(counted(&db), (1, 0, vec![(1_000, 3)]));
}

#[test]
fn a_batch_one_over_the_budget_appends_none_and_counts_none() {
    let mut db = store();
    spent(&db, 598);
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Own);
    let events: [(&'static str, &[u8]); 3] = [("NoteWritten", b"{}"); 3];
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit_batch(&events)),
        failed("capability_emit_budget")
    );
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit_batch(&events[..2])),
        Ok(())
    );
    drop(log);
    tx.commit().unwrap();
    assert_eq!(logged(&db).len(), 2);
    assert_eq!(counted(&db), (1, 1, vec![(1_000, 600)]));
}

/// An engine event of the plugins aggregate the rows append beside plugin emits.
fn engine_draft() -> Draft<'static> {
    Draft {
        aggregate: Aggregate::Plugins.into(),
        kind: "EngineTick",
        schema: 1,
        at_ms: AT,
        body: b"{}",
    }
}

#[test]
fn an_engine_append_and_a_plugin_emit_share_one_revision_in_either_order_and_mode() {
    for mode in [Append::Request { next: 1 }, Append::Own] {
        for engine_first in [true, false] {
            let mut db = store();
            let tx = db.transaction().unwrap();
            let log = TxLog::new(&tx, mode);
            let engine = || log.with(|appender| Ok(appender.append(&engine_draft())?));
            if engine_first {
                engine().unwrap();
            }
            assert_eq!(
                call(&log, &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
                Ok(())
            );
            if !engine_first {
                engine().unwrap();
            }
            drop(log);
            tx.commit().unwrap();
            let rows = logged(&db);
            let mut kinds: Vec<&str> = rows.iter().map(|row| row.1.as_str()).collect();
            if !engine_first {
                kinds.reverse();
            }
            assert_eq!(
                kinds,
                ["EngineTick", "plugin.note-p.NoteWritten"],
                "{mode:?}"
            );
            assert!(rows.iter().all(|row| row.3 == 1), "{mode:?} {engine_first}");
            let events = i64::from(mode == Append::Own);
            assert_eq!(counted(&db).0, 1);
            assert_eq!(counted(&db).1, events);
        }
    }
}

#[test]
fn an_emit_refused_on_the_first_append_leaves_the_log_open_for_a_later_one() {
    let mut db = store();
    spent(&db, 600);
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 1 });
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
        failed("capability_emit_budget")
    );
    log.with(|appender| Ok(appender.append(&engine_draft())?))
        .unwrap();
    drop(log);
    tx.commit().unwrap();
    assert_eq!(logged(&db).len(), 1);
    assert_eq!(counted(&db).0, 1);
}

#[test]
fn an_append_refused_after_the_log_opened_undoes_the_open_and_a_later_append_reopens_it() {
    for mode in [Append::Request { next: 1 }, Append::Own] {
        let mut db = store();
        let before = counted(&db);
        let tx = db.transaction().unwrap();
        let log = TxLog::new(&tx, mode);
        assert_eq!(
            call(&log, &LONG, |caller| caller.emit(LONG_KIND, b"{}")),
            failed("capability_emit_log")
        );
        assert_eq!(counted(&tx), before, "{mode:?}");
        log.with(|appender| Ok(appender.append(&engine_draft())?))
            .unwrap();
        drop(log);
        tx.commit().unwrap();
        assert_eq!(logged(&db).len(), 1, "{mode:?}");
        assert_eq!(counted(&db).0, 1, "{mode:?}");
        assert_eq!(counted(&db).1, i64::from(mode == Append::Own), "{mode:?}");
    }
}

#[test]
fn a_provider_emit_one_hop_down_a_served_call_is_appended_under_the_provider_id() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 1 });
    let grants = grants();
    let sink = EngineEmits::new(&log, AT);
    let gateway = Gateway::new(&grants, &Silent, &AllOn).with_emits(&sink);
    let served = gateway.bind("caller-p").serve(
        &WRITE,
        (),
        |_| Ok(()),
        |provider, ()| provider.emit("NoteWritten", b"{}"),
        |_| Ok(()),
    );
    assert_eq!(served, Ok(()));
    drop(log);
    tx.commit().unwrap();
    assert_eq!(logged(&db), [note_row(1)]);
}

/// The quit settings the shared-request rows save.
fn quit() -> crate::quit_settings::QuitSettings {
    crate::quit_settings::QuitSettings {
        on_quit: crate::quit_settings::OnQuit::Stop,
        left_running: crate::quit_settings::LeftRunning::Never,
        hours: 12,
    }
}

#[test]
fn an_owner_save_and_a_plugin_emit_in_one_request_share_its_revision_in_either_order() {
    for save_first in [true, false] {
        let mut db = store();
        let tx = db.transaction().unwrap();
        let log = TxLog::new(&tx, Append::Request { next: 1 });
        let save = || crate::settings_log::save_quit_in(&log, &quit());
        if save_first {
            assert!(save().is_ok(), "{save_first}");
        }
        assert_eq!(
            call(&log, &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
            Ok(()),
            "{save_first}"
        );
        if !save_first {
            assert!(save().is_ok(), "{save_first}");
        }
        drop(log);
        tx.commit().unwrap();
        let rows = logged(&db);
        assert_eq!(rows.len(), 2, "{save_first}");
        assert!(rows.iter().all(|row| row.3 == 1), "{save_first}");
        assert_eq!(counted(&db).0, 1, "{save_first}");
    }
}

#[test]
fn an_emit_in_a_read_transaction_is_refused_before_any_statement() {
    let mut db = store();
    let before = counted(&db);
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Read);
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
        failed("capability_emit_log")
    );
    assert_eq!(
        log.with(|appender| Ok(appender.append(&engine_draft())?))
            .err(),
        Some(crate::engine::EngineError(
            "state_log_read_transaction".to_owned()
        ))
    );
    drop(log);
    tx.commit().unwrap();
    assert!(logged(&db).is_empty());
    assert_eq!(counted(&db), before);
}

/// The rows of the three app plugin tables and of `plugin_records`, as counts. Input: the
/// connection. Output: the four counts.
fn plugin_tables(db: &Connection) -> [i64; 4] {
    [
        "app_plugin_secrets",
        "app_plugin_state",
        "app_plugin_trust",
        "plugin_records",
    ]
    .map(|table| {
        db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    })
}

#[test]
fn an_unknown_plugin_kind_replays_as_opaque_and_leaves_plugin_records_and_app_plugin_tables_unchanged()
 {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 1 });
    assert_eq!(
        call(&log, &WRITE, |caller| caller
            .emit("NoteWritten", b"{\"opaque\":1}")),
        Ok(())
    );
    drop(log);
    tx.commit().unwrap();
    let before = plugin_tables(&db);

    let tx = db.transaction().unwrap();
    crate::app_plugins::log::rebuild(&tx).unwrap();
    let mut seen = Vec::new();
    let last = crate::state_log::replay(&tx, Aggregate::Plugins, 0, |logged| {
        seen.push((logged.kind.clone(), logged.body.clone()));
        Ok(kernel_storage::namespace::apply(&tx, logged)?)
    })
    .unwrap();
    tx.commit().unwrap();

    assert_eq!(last, 1);
    assert_eq!(
        seen,
        [(
            "plugin.note-p.NoteWritten".to_owned(),
            b"{\"opaque\":1}".to_vec()
        )]
    );
    assert_eq!(plugin_tables(&db), before);
}

/// Emits one `NoteWritten` at a time in its own committed own-writer transaction. Inputs:
/// the store and the time. Output: none.
fn emitted_at(db: &mut Connection, at_ms: u64) {
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Own);
    assert_eq!(
        call_at(&log, at_ms, &WRITE, |caller| caller
            .emit("NoteWritten", b"{\"n\":1}")),
        Ok(())
    );
    drop(log);
    tx.commit().unwrap();
}

/// Whether each log row's body is the tombstone, in seq order. Input: the store. Output:
/// the flags.
fn bodies_gone(db: &Connection) -> Vec<bool> {
    db.prepare("SELECT body FROM state_log ORDER BY seq")
        .unwrap()
        .query_map([], |row| row.get::<_, Vec<u8>>(0))
        .unwrap()
        .map(|body| body.unwrap() == kernel_storage::state_log::TOMBSTONE)
        .collect()
}

/// One day of the keep window.
const DAY: u64 = kernel_storage::plugin_emits::DAY_MS;

#[test]
fn plugin_pruning_runs_with_the_dev_compaction_switch_off() {
    let mut db = store();
    assert_eq!(
        crate::log_compaction::load(&db).unwrap(),
        crate::log_compaction::LogCompaction::Off
    );
    emitted_at(&mut db, DAY);
    emitted_at(&mut db, 31 * DAY + 60_000);
    assert_eq!(bodies_gone(&db), [true, false]);
}

#[test]
fn replay_after_compaction_returns_ok_and_equal_projections() {
    let mut db = store();
    emitted_at(&mut db, DAY);
    emitted_at(&mut db, DAY + 60_000);
    let projected = |db: &mut Connection| {
        let tx = db.transaction().unwrap();
        crate::app_plugins::log::rebuild(&tx).unwrap();
        let last = crate::state_log::replay(&tx, Aggregate::Plugins, 0, |logged| {
            Ok(kernel_storage::namespace::apply(&tx, logged)?)
        })
        .unwrap();
        tx.commit().unwrap();
        (last, plugin_tables(db))
    };
    let before = projected(&mut db);
    emitted_at(&mut db, 40 * DAY);
    assert_eq!(bodies_gone(&db), [true, true, false]);
    let after = projected(&mut db);
    assert_eq!(after.1, before.1);
    assert_eq!(after.0, before.0 + 1);
}

/// The owner's save is checked, logged as a settings event and used by the next pass:
/// keep 7 days tombstones an event the default 30 would keep. The settings event itself is
/// stamped with the wall clock, so the pass stops at it and keeps every later row.
#[test]
fn the_keep_days_the_owner_saves_is_logged_used_and_bounded() {
    let mut db = store();
    emitted_at(&mut db, DAY);
    let tx = db.transaction().unwrap();
    let revision = u64::try_from(counted(&tx).0).unwrap();
    let refused = crate::settings_log::owner(
        &tx,
        &crate::protocol::Command::OwnerPluginEventsKeep { days: 366 },
        revision,
    );
    assert_eq!(
        refused.err(),
        Some(crate::engine::EngineError(
            "plugin_events_keep_bounds".to_owned()
        ))
    );
    assert_eq!(counted(&tx).0, 1);
    let saved = crate::settings_log::owner(
        &tx,
        &crate::protocol::Command::OwnerPluginEventsKeep { days: 7 },
        revision,
    );
    assert_eq!(saved.unwrap(), crate::protocol::Outcome::Applied);
    tx.commit().unwrap();
    assert_eq!(kernel_storage::plugin_emits::keep_days(&db), Ok(7));
    let kinds: Vec<String> = logged(&db).into_iter().map(|row| row.1).collect();
    assert_eq!(
        kinds,
        [
            "plugin.note-p.NoteWritten",
            crate::settings_log::KIND_PLUGIN_EVENTS_KEEP
        ]
    );

    emitted_at(&mut db, 8 * DAY + 60_000);
    assert_eq!(bodies_gone(&db), [true, false, false]);
}

/// A savepoint close that fails whatever it is asked, as a lost savepoint would.
fn failing_close(_: &rusqlite::Transaction<'_>, _: bool) -> rusqlite::Result<()> {
    Err(rusqlite::Error::InvalidQuery)
}

#[test]
fn a_failed_savepoint_close_poisons_the_log_and_every_later_emit_and_append_refuses() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 1 });
    let grants = grants();
    let broken = EngineEmits::new(&log, AT).with_close(failing_close);
    let gateway = Gateway::new(&grants, &Silent, &AllOn).with_emits(&broken);
    assert_eq!(
        gateway.bind_for("note-p", &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
        failed("capability_emit_log")
    );
    assert!(log.is_poisoned());
    let budget = counted(&tx).2;
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
        failed("capability_emit_log")
    );
    assert_eq!(counted(&tx).2, budget, "the later emit opened no savepoint");
    assert_eq!(
        log.with(|appender| Ok(appender.append(&engine_draft())?))
            .err(),
        Some(crate::engine::EngineError(
            "plugin_emit_log_poisoned".to_owned()
        ))
    );
}

#[test]
fn an_autocommit_connection_poisons_the_log_before_any_savepoint() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    tx.execute_batch("COMMIT").unwrap();
    assert!(tx.is_autocommit());
    let log = TxLog::new(&tx, Append::Own);
    let before = counted(&tx);
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
        failed("capability_emit_log")
    );
    assert!(log.is_poisoned());
    assert!(tx.is_autocommit(), "no savepoint opened a transaction");
    assert_eq!(counted(&tx), before);
    assert!(logged(&tx).is_empty());
}

#[test]
fn a_poisoned_log_fails_the_owners_save_in_the_same_request() {
    let mut db = store();
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 1 });
    log.poison();
    assert_eq!(
        crate::settings_log::save_quit_in(&log, &quit()).err(),
        Some(crate::engine::EngineError(
            "plugin_emit_log_poisoned".to_owned()
        ))
    );
    assert_eq!(
        log.healthy().err(),
        Some(crate::engine::EngineError(
            "plugin_emit_log_poisoned".to_owned()
        ))
    );
    assert_eq!(counted(&tx).0, 0);
}

#[test]
fn a_refused_emit_whose_rollback_succeeds_keeps_the_log_usable() {
    let mut db = store();
    spent(&db, 600);
    let tx = db.transaction().unwrap();
    let log = TxLog::new(&tx, Append::Request { next: 1 });
    assert_eq!(
        call(&log, &WRITE, |caller| caller.emit("NoteWritten", b"{}")),
        failed("capability_emit_budget")
    );
    assert!(!log.is_poisoned());
    assert_eq!(log.healthy(), Ok(()));
    log.with(|appender| Ok(appender.append(&engine_draft())?))
        .unwrap();
}

/// Every engine gateway built in shipped code chains the emit sink on its `Gateway::new(`
/// line, so no plugin call path reaches a gateway that drops events. The two folder moves
/// alone build a bare one: they hold no transaction, their capabilities declare no events,
/// and a bare gateway refuses every emit, so a move capability that gains an event fails here.
#[test]
fn every_prod_gateway_carries_the_emit_sink() {
    const UNLOGGED: [(&str, &str); 2] = [
        ("move_with", "fs.move_project"),
        ("home_move_with", "fs.move_home"),
    ];
    let sources = [
        ("sdk_deliver.rs", include_str!("../sdk_deliver.rs"), 1),
        ("sdk_fs.rs", include_str!("../sdk_fs.rs"), 3),
        ("sdk_projects.rs", include_str!("../sdk_projects.rs"), 1),
        ("sdk_slice.rs", include_str!("../sdk_slice.rs"), 1),
    ];
    let mut unlogged = Vec::new();
    for (file, source, count) in sources {
        let mut function = "";
        let mut built = 0;
        for line in source.lines() {
            if let Some(name) = declared_function(line) {
                function = name;
            }
            if line.contains("Gateway::new(") {
                built += 1;
                if !line.contains(".with_emits(") {
                    unlogged.push((file, function));
                }
            }
        }
        assert_eq!(built, count, "{file}");
    }
    assert_eq!(
        unlogged,
        UNLOGGED
            .map(|(function, _)| ("sdk_fs.rs", function))
            .to_vec()
    );
    for (_, capability) in UNLOGGED {
        let emits = PERMISSIONS
            .iter()
            .find(|permission| permission.name == capability)
            .map(|permission| permission.emits);
        assert_eq!(emits, Some(&[] as &[&str]), "{capability}");
    }
}

/// The name a top-level function declaration line declares. Input: one source line.
/// Output: the name, or `None` for any other line.
fn declared_function(line: &str) -> Option<&str> {
    let rest = line
        .strip_prefix("pub(crate) fn ")
        .or_else(|| line.strip_prefix("pub fn "))
        .or_else(|| line.strip_prefix("fn "))?;
    rest.split(['(', '<']).next()
}
