use std::cell::Cell;

use bus_gateway::{Gateway, Switches};
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::storage;

use super::HostSwitches;
use crate::gateway::{HostRefusals, bundled_grants};
use crate::store;

/// Writes one switch row as the plugin host's write path does. Inputs: the connection, the
/// row key and the state.
fn write(db: &Connection, key: &str, enabled: bool) {
    db.execute(
        "INSERT INTO app_plugin_state (name, enabled) VALUES (?1, ?2)",
        rusqlite::params![key, enabled],
    )
    .unwrap();
}

/// Runs one storage read as the workflow plugin through the real grant table and the given
/// switches. Output: the refusal, and whether the provider ran.
fn workflow_read(switches: &HostSwitches) -> (Result<(), Refusal>, bool) {
    let refusals = HostRefusals::new();
    let gateway = Gateway::new(bundled_grants(), &refusals, switches);
    let ran = Cell::new(false);
    let result = gateway.bind("workflow").call(
        &storage::KEYS,
        (),
        |()| Ok(()),
        |()| {
            ran.set(true);
            Ok(())
        },
        |()| Ok(()),
    );
    (result, ran.get())
}

/// A fresh store has every bundled plugin on: no switch row exists and each
/// reads on.
#[test]
fn a_fresh_store_has_every_bundled_plugin_on() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    let rows: i64 = db
        .query_row("SELECT COUNT(*) FROM app_plugin_state", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 0);
    let switches = HostSwitches::load(&db);
    let foundation = BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.tier != kernel_plugin_host::permission::Tier::T3);
    assert_eq!(foundation.count(), 12);
    for grant in &BUNDLED_GRANTS {
        assert!(switches.is_on(grant.plugin), "{} on", grant.plugin);
    }
}

/// A plugin the owner turned off reads off and no other does.
#[test]
fn an_off_code_plugin_reads_off_and_the_rest_stay_on() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    write(&db, "code:comms", false);
    write(&db, "code:projects", true);
    let switches = HostSwitches::load(&db);
    for grant in &BUNDLED_GRANTS {
        assert_eq!(switches.is_on(grant.plugin), grant.plugin != "comms");
    }
}

/// The gateway admits a switched-on plugin's call and refuses a switched-off plugin's with
/// `PluginOff` before the provider runs.
#[test]
fn the_gateway_refuses_a_plugin_that_is_switched_off() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    let on = HostSwitches::load(&db);
    assert_eq!(workflow_read(&on), (Ok(()), true));
    write(&db, "code:workflow", false);
    let off = HostSwitches::load(&db);
    let (result, ran) = workflow_read(&off);
    assert_eq!(
        result,
        Err(Refusal::PluginOff {
            capability: "storage.keys"
        })
    );
    assert!(!ran);
}

/// A switch the owner wrote is read again after the host restarts: the store file holds it.
#[test]
fn a_switch_survives_a_host_restart() {
    let root = tempfile::tempdir().unwrap();
    {
        let db = store::open(root.path()).unwrap();
        write(&db, "code:workflow", false);
    }
    let db = store::open(root.path()).unwrap();
    let switches = HostSwitches::load(&db);
    assert!(!switches.is_on("workflow"));
    assert!(switches.is_on("context"));
}

/// A row under a bare plugin id, the 2.4.4 shape, never switches a plugin off, and a 2.4.4
/// data folder's database beside the host's state root is never opened.
#[test]
fn the_table_never_reads_2_4_4_data() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    write(&db, "workflow", false);
    write(&db, "code:not-a-plugin", false);
    let old = tempfile::tempdir().unwrap();
    {
        let legacy =
            Connection::open(old.path().join(kernel_common::names::ENGINE_DATABASE)).unwrap();
        kernel_plugin_host::store::initialize(&legacy).unwrap();
        write(&legacy, "code:context", false);
    }
    let switches = HostSwitches::load(&db);
    assert!(switches.is_on("workflow"));
    assert!(switches.is_on("context"));
}

/// A store whose switch table cannot be read answers every plugin off.
#[test]
fn a_store_that_will_not_load_reads_every_plugin_off() {
    let db = Connection::open_in_memory().unwrap();
    let switches = HostSwitches::load(&db);
    for grant in &BUNDLED_GRANTS {
        assert!(!switches.is_on(grant.plugin), "{} off", grant.plugin);
    }
    assert!(!switches.is_on("anything"));
    let (result, ran) = workflow_read(&switches);
    assert!(matches!(result, Err(Refusal::PluginOff { .. })));
    assert!(!ran);
}

/// An off set naming a plugin that is not bundled trips the invariant.
#[test]
#[should_panic(expected = "an off switch names only a bundled plugin")]
fn an_off_set_naming_an_unknown_plugin_trips_the_assert() {
    HostSwitches::from_off(["stranger".to_owned()].into());
}

/// A read set replaced by a later one is replaced for every holder of the switches.
#[test]
fn a_reload_reaches_every_holder_of_the_switches() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    let switches = HostSwitches::load(&db);
    let held = switches.clone();
    write(&db, "code:github", false);
    assert!(held.is_on("github"));
    switches.switched(&db, "github", false);
    assert!(!held.is_on("github"));
}

/// When the read after a switch fails, the set held stays with that one change applied, and
/// no other plugin changes.
#[test]
fn a_switch_that_cannot_be_read_back_changes_only_its_plugin() {
    let root = tempfile::tempdir().unwrap();
    let db = store::open(root.path()).unwrap();
    write(&db, "code:comms", false);
    let switches = HostSwitches::load(&db);
    let unreadable = Connection::open_in_memory().unwrap();
    switches.switched(&unreadable, "github", false);
    for grant in &BUNDLED_GRANTS {
        let off = ["comms", "github"].contains(&grant.plugin);
        assert_eq!(switches.is_on(grant.plugin), !off, "{}", grant.plugin);
    }
    switches.switched(&unreadable, "comms", true);
    assert!(switches.is_on("comms") && switches.is_on("settings-ui"));
    assert!(!switches.is_on("github"));
}

/// A set that was never read stays unread until a read works, whatever is switched.
#[test]
fn a_switch_on_an_unread_set_turns_nothing_else_on() {
    let unreadable = Connection::open_in_memory().unwrap();
    let switches = HostSwitches::load(&unreadable);
    switches.switched(&unreadable, "github", true);
    for grant in &BUNDLED_GRANTS {
        assert!(!switches.is_on(grant.plugin), "{}", grant.plugin);
    }
}
