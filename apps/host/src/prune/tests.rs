use super::{Held, Ticked, floor, held, run, tick};
use crate::sdk_emit::tests::{AT, ENDED, FLOW, body, call, grants, logged, passing, store};
use crate::sdk_storage::HostLog;
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use kernel_plugin_host::permission::{BundledGrant, Tier};
use kernel_storage::StorageError;
use kernel_storage::plugin_emits::{DAY_MS, MINUTE_MS};
use kernel_storage::state_log::TOMBSTONE;
use kernel_storage::subscriptions;
use rusqlite::{Connection, Transaction};
use std::cell::{Cell, RefCell};

/// The stem FLOW serves.
const STEM: &str = "workflow";

/// A second event kind of the same stem.
const STEPPED: &str = "WorkflowStepped";

/// FLOW's subscription to its own stem, the one a row's floor is read from.
fn holding(kinds: &[&'static str]) -> Vec<Held> {
    vec![Held {
        plugin: FLOW,
        stem: STEM,
        kinds: kinds.to_vec(),
    }]
}

/// A store of the emit rows with the cursor table made and FLOW's cursor started at the
/// empty log. Output: its folder and connection.
fn watched() -> (tempfile::TempDir, Connection) {
    let (temp, mut db) = store();
    subscriptions::initialize(&db).unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(subscriptions::start(&tx, FLOW, STEM).unwrap(), 0);
    tx.commit().unwrap();
    (temp, db)
}

/// Logs one event at a time, each in its own request, with no floor. Inputs: the store, the
/// kind and the time. Output: none.
fn log_at(db: &mut Connection, kind: &'static str, at_ms: u64) {
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        let none = |_: &Transaction<'_>| -> Result<Option<u64>, StorageError> { Ok(None) };
        call(&log, at_ms, &none, |caller| caller.emit(kind, b"{}")).unwrap();
    }
    tx.commit().unwrap();
}

/// Moves FLOW's cursor to a seq. Inputs: the store and the seq. Output: none.
fn read_to(db: &mut Connection, seq: u64) {
    let tx = db.transaction().unwrap();
    subscriptions::advance(&tx, FLOW, STEM, seq, 0).unwrap();
    tx.commit().unwrap();
}

/// Which logged events hold the tombstone, in seq order. Input: the store. Output: them.
fn tombstoned(db: &Connection) -> Vec<bool> {
    logged(db)
        .iter()
        .map(|(_, _, _, body)| body.as_slice() == TOMBSTONE)
        .collect()
}

/// Whether a checkpoint is owed after a prune. Input: the store. Output: the answer.
fn owed(db: &Connection) -> bool {
    db.query_row("SELECT owed FROM plugin_events_swept", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn an_old_unread_event_survives_a_plugins_first_emit_of_a_minute() {
    let late = 40 * DAY_MS;
    for (real, gone) in [(true, [false, false, false]), (false, [true, true, false])] {
        let (_temp, mut db) = watched();
        log_at(&mut db, ENDED, DAY_MS);
        log_at(&mut db, ENDED, DAY_MS + MINUTE_MS);
        let grants = grants();
        let subscriptions = holding(&[ENDED]);
        let floor = |tx: &Transaction<'_>| match real {
            true => floor(tx, &grants, &subscriptions),
            false => Ok(None),
        };
        let tx = db.transaction().unwrap();
        {
            let log = HostLog::writing(&tx, passing(), body);
            call(&log, late, &floor, |caller| caller.emit(ENDED, b"{}")).unwrap();
        }
        tx.commit().unwrap();
        assert_eq!(tombstoned(&db), gone, "real floor {real}");
    }
}

#[test]
fn the_floor_is_the_seq_before_the_oldest_unread_record_of_any_kind() {
    let (_temp, mut db) = watched();
    let grants = grants();
    let both = holding(&[ENDED, STEPPED]);
    assert_eq!(
        floor(&db, &grants, &both),
        Ok(None),
        "an empty log holds nothing"
    );
    log_at(&mut db, ENDED, AT);
    log_at(&mut db, STEPPED, AT);
    assert_eq!(floor(&db, &grants, &both), Ok(Some(0)));
    assert_eq!(floor(&db, &grants, &holding(&[STEPPED])), Ok(Some(1)));
    read_to(&mut db, 1);
    assert_eq!(floor(&db, &grants, &both), Ok(Some(1)));
    read_to(&mut db, 2);
    assert_eq!(floor(&db, &grants, &both), Ok(None));
}

#[test]
fn a_subscription_without_a_cursor_or_a_read_grant_holds_nothing_back() {
    let (_temp, mut db) = watched();
    log_at(&mut db, ENDED, AT);
    let grants = grants();
    let stranger = Held {
        plugin: "stranger",
        stem: STEM,
        kinds: vec![ENDED],
    };
    let unstarted = Held {
        plugin: "asker",
        stem: STEM,
        kinds: vec![ENDED],
    };
    assert_eq!(floor(&db, &grants, &[stranger, unstarted]), Ok(None));
}

#[test]
fn a_tick_prunes_old_events_with_no_emit_and_settles_what_an_emit_left_owed() {
    let (_temp, mut db) = watched();
    let late = 40 * DAY_MS;
    log_at(&mut db, ENDED, DAY_MS);
    log_at(&mut db, ENDED, DAY_MS + MINUTE_MS);
    read_to(&mut db, 2);
    log_at(&mut db, ENDED, late);
    assert_eq!(
        tombstoned(&db),
        [true, true, false],
        "the emit's pass pruned"
    );
    assert!(owed(&db), "the emit's pass owes a checkpoint");
    let ticked = tick(&mut db, late, &grants(), &holding(&[ENDED])).unwrap();
    assert_eq!(ticked, Ticked::default(), "no pass had work");
    assert!(!owed(&db), "the tick settled it");
}

#[test]
fn a_tick_stops_at_the_floor_and_a_later_tick_goes_past_it() {
    let (_temp, mut db) = watched();
    let late = 40 * DAY_MS;
    log_at(&mut db, ENDED, DAY_MS);
    log_at(&mut db, ENDED, DAY_MS + MINUTE_MS);
    let grants = grants();
    let subscriptions = holding(&[ENDED]);
    assert_eq!(
        tick(&mut db, late, &grants, &subscriptions).unwrap(),
        Ticked::default()
    );
    assert_eq!(tombstoned(&db), [false, false]);
    read_to(&mut db, 1);
    let ticked = tick(&mut db, late, &grants, &subscriptions).unwrap();
    assert_eq!(
        ticked,
        Ticked {
            passes: 1,
            tombstoned: 1
        }
    );
    assert_eq!(tombstoned(&db), [true, false]);
    assert!(!owed(&db));
}

#[test]
fn a_tick_of_a_store_with_no_log_does_nothing() {
    let (_temp, mut db) = store();
    let ticked = tick(&mut db, 40 * DAY_MS, &grants(), &[]).unwrap();
    assert_eq!(ticked, Ticked::default());
}

#[test]
fn a_tick_that_finds_the_store_held_by_another_writer_ends_without_an_error() {
    let (temp, mut db) = watched();
    log_at(&mut db, ENDED, DAY_MS);
    read_to(&mut db, 1);
    db.busy_timeout(std::time::Duration::ZERO).unwrap();
    let other = Connection::open(temp.path().join(kernel_common::names::ENGINE_DATABASE)).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let ticked = tick(&mut db, 40 * DAY_MS, &grants(), &holding(&[ENDED]));
    assert_eq!(ticked, Ok(Ticked::default()));
    other.execute_batch("ROLLBACK").unwrap();
    assert_eq!(tombstoned(&db), [false]);
    let ticked = tick(&mut db, 40 * DAY_MS, &grants(), &holding(&[ENDED])).unwrap();
    assert_eq!(ticked.tombstoned, 1);
}

#[test]
fn the_periodic_run_prunes_without_an_emit_once_its_clock_reaches_the_keep_days() {
    let (_temp, mut db) = watched();
    log_at(&mut db, ENDED, DAY_MS);
    read_to(&mut db, 1);
    let clock = Cell::new(2 * DAY_MS);
    let waits = Cell::new(0_u32);
    let seen = RefCell::new(Vec::new());
    run(
        &mut db,
        &grants(),
        &holding(&[ENDED]),
        || clock.get(),
        || {
            waits.set(waits.get() + 1);
            clock.set(40 * DAY_MS);
            waits.get() < 3
        },
        |result| seen.borrow_mut().push(result.clone()),
    );
    let ticked = |passes, tombstoned| Ok(Ticked { passes, tombstoned });
    assert_eq!(
        seen.into_inner(),
        [ticked(0, 0), ticked(1, 1), ticked(0, 0)],
        "one tick at start, one after each wait that went on, none after the one that ended"
    );
    assert_eq!(tombstoned(&db), [true]);
}

/// A grant that subscribes to the entries. Inputs: the plugin and the entries. Output: it.
fn subscriber(plugin: &'static str, entries: Vec<&'static str>) -> BundledGrant {
    BundledGrant {
        plugin,
        tier: Tier::T1,
        permissions: &[],
        essential: false,
        capabilities: &[],
        subscribes: Box::leak(entries.into_boxed_slice()),
    }
}

#[test]
fn subscriptions_are_built_per_plugin_and_stem_in_first_named_order() {
    let table = [
        subscriber("a", vec!["x.One", "y.Two", "x.Three"]),
        subscriber("quiet", vec![]),
        subscriber("b", vec!["x.One"]),
    ];
    let built = held(&table);
    let keys: Vec<(&str, &str, Vec<&str>)> = built
        .iter()
        .map(|held| (held.plugin, held.stem, held.kinds.clone()))
        .collect();
    assert_eq!(
        keys,
        [
            ("a", "x", vec!["One", "Three"]),
            ("a", "y", vec!["Two"]),
            ("b", "x", vec!["One"]),
        ]
    );
}

#[test]
#[should_panic(expected = "a granted subscription is <stem>.<Kind>")]
fn a_subscription_entry_without_a_stem_panics() {
    held(&[subscriber("a", vec!["Bare"])]);
}

#[test]
#[should_panic(expected = "at most 64 kinds")]
fn a_subscription_of_more_than_a_page_of_kinds_panics() {
    let entries: Vec<&'static str> = (0..65)
        .map(|at| &*Box::leak(format!("x.K{at}").into_boxed_str()))
        .collect();
    held(&[subscriber("a", entries)]);
}

#[test]
fn the_bundled_subscriptions_are_exactly_the_grant_tables_and_name_stems_providers_serve() {
    let grants = crate::gateway::bundled_grants();
    let built = super::bundled_held();
    assert_eq!(built, held(&BUNDLED_GRANTS).as_slice());
    let named: usize = BUNDLED_GRANTS
        .iter()
        .map(|grant| grant.subscribes.len())
        .sum();
    assert_eq!(
        built.iter().map(|held| held.kinds.len()).sum::<usize>(),
        named
    );
    for held in built {
        assert!(grants.provider_of(held.stem).is_some(), "{held:?}");
    }
}

#[test]
fn the_prune_thread_ticks_at_its_start_and_ends_when_the_host_stops() {
    let (temp, mut db) = store();
    subscriptions::initialize(&db).unwrap();
    log_at(&mut db, ENDED, DAY_MS);
    let writer = Connection::open(temp.path().join(kernel_common::names::ENGINE_DATABASE)).unwrap();
    let serving = std::sync::Arc::new(crate::serving::Serving::new());
    let pruner = super::spawn(writer, std::sync::Arc::clone(&serving)).unwrap();
    serving.stop();
    pruner.join().unwrap();
    assert_eq!(tombstoned(&db), [true]);
}

#[test]
fn the_bundled_sink_prunes_an_old_event_on_a_plugins_first_emit_of_a_minute() {
    use crate::sdk_emit::HostEmits;
    use bus_gateway::Emits;
    let (_temp, mut db) = store();
    subscriptions::initialize(&db).unwrap();
    log_at(&mut db, ENDED, DAY_MS);
    let tx = db.transaction().unwrap();
    {
        let log = HostLog::writing(&tx, passing(), body);
        let sink = HostEmits::bundled(&log, 40 * DAY_MS);
        assert_eq!(sink.emitted(FLOW, &[(ENDED, b"{}")]), Ok(()));
    }
    tx.commit().unwrap();
    assert_eq!(tombstoned(&db), [true, false]);
}
