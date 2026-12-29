use super::{QUIT_KEY, SANDBOX_KEY, SettingsCaps};
use crate::daemon::dispatch::{Dispatch, Phase};
use crate::projects_served_tests::owner_confirmed;
use crate::sdk_emit::HostEmits;
use crate::sdk_storage::HostLog;
use crate::serving::Serving;
use crate::switches::HostSwitches;
use bus_gateway::{AllOn, Confirmed, Confirms, Gateway, Grants};
use kernel_common::names::ENGINE_DATABASE;
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use kernel_storage::StorageError;
use kernel_storage::namespace::{self, Namespace, PLUGINS};
use kernel_storage::state_log::{AggregateName, Appender, FenceCheck};
use rusqlite::Connection;
use sdk::generated::{sandbox, settings};
use sdk::{Refusal, Tier};
use sdk_host::{Bound, Providers};
use serde_json::{Value, json};
use std::sync::Arc;

const PLUGIN: &str = "screen";
const AT_MS: u64 = 7;

struct Silent;

impl bus_gateway::Refusals for Silent {
    fn refused(&self, _: &'static str, _: &sdk::Capability, _: &Refusal) {}
}

pub(super) fn store() -> (tempfile::TempDir, Connection) {
    let temp = tempfile::tempdir().unwrap();
    let db = Connection::open(temp.path().join(ENGINE_DATABASE)).unwrap();
    db.execute_batch(
        "CREATE TABLE state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
         INSERT INTO state VALUES (1, 0);
         CREATE TABLE events (cursor INTEGER PRIMARY KEY, body TEXT NOT NULL);",
    )
    .unwrap();
    namespace::initialize(&db).unwrap();
    kernel_storage::plugin_emits::initialize(&db).unwrap();
    (temp, db)
}

fn body(revision: u64) -> Result<String, StorageError> {
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"row-{revision}","client_id":"row"}}"#
    ))
}

fn passing() -> FenceCheck {
    Box::new(|_| Ok(()))
}

fn known(name: &str) -> Option<AggregateName> {
    (name == PLUGINS.name()).then_some(PLUGINS)
}

pub(super) fn call<T>(
    db: &mut Connection,
    act: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    call_with(db, None, act)
}

/// [`call`] of a sandbox save the owner confirmed.
fn owner_save<T>(
    db: &mut Connection,
    act: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    call_with(db, Some(owner_confirmed("sandbox.save_settings")), act)
}

/// [`call`] by a host that has seen the given agents: any, and any accepted.
pub(super) fn call_seeing<T>(
    db: &mut Connection,
    seen: (bool, bool),
    act: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    call_as(db, None, seen, act)
}

fn call_with<T>(
    db: &mut Connection,
    proof: Option<Confirmed>,
    act: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    call_as(db, proof, (false, false), act)
}

fn call_as<T>(
    db: &mut Connection,
    proof: Option<Confirmed>,
    seen: (bool, bool),
    act: impl FnOnce(&Bound<'_, '_>) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let grants = Grants::new(&[(
        PLUGIN,
        Tier::T1,
        &[
            "settings.read",
            "settings.write",
            "sandbox.settings_read",
            "sandbox.settings_write",
        ],
    )])
    .unwrap();
    let tx = db.transaction().unwrap();
    let log = HostLog::writing(&tx, passing(), body);
    let agents = move || seen;
    let caps = SettingsCaps::new(&log, AT_MS).seeing(&agents);
    let emits = HostEmits::bundled(&log, AT_MS);
    let gateway = Gateway::new(&grants, &Silent, &AllOn).with_emits(&emits);
    let gateway = match proof {
        Some(proof) => gateway.confirming(proof),
        None => gateway,
    };
    let providers = Providers {
        settings: &caps,
        sandbox: &caps,
        ..Providers::NONE
    };
    let result = act(&Bound::new(gateway.bind(PLUGIN), &providers));
    log.healthy().unwrap();
    drop(log);
    match result.is_ok() {
        true => tx.commit().unwrap(),
        false => tx.rollback().unwrap(),
    }
    result
}

pub(super) fn seed(db: &mut Connection, key: &str, value: &[u8]) {
    let tx = db.transaction().unwrap();
    let mut log =
        Appender::own(&tx, passing(), known, |revision| Ok(format!("r{revision}"))).unwrap();
    let ns = Namespace::host();
    namespace::put(&mut log, &ns, key, value, AT_MS).unwrap();
    drop(log);
    tx.commit().unwrap();
}

fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

fn quit(hours: u16) -> settings::QuitSettings {
    settings::QuitSettings {
        on_quit: settings::OnQuit::Stop,
        left_running: settings::LeftRunning::Never,
        hours,
    }
}

fn read_quit(db: &mut Connection) -> settings::QuitSettings {
    call(db, |host| settings::quit(host)).unwrap()
}

fn read_sandbox(db: &mut Connection) -> sandbox::StoredSandboxSettings {
    call(db, |host| sandbox::settings(host)).unwrap()
}

fn chosen() -> sandbox::SandboxSettings {
    sandbox::SandboxSettings {
        linux_sockets: sandbox::LinuxSockets::TcpPorts,
        linux_supervisor: sandbox::LinuxSupervisor::Off,
        linux_strict: sandbox::LinuxStrict::On,
    }
}

#[test]
fn a_never_saved_setting_reads_as_2_4_4s_default() {
    let (_temp, mut db) = store();
    assert_eq!(
        read_quit(&mut db),
        settings::QuitSettings {
            on_quit: settings::OnQuit::KeepRunning,
            left_running: settings::LeftRunning::AfterHours,
            hours: 24,
        }
    );
    let stored = read_sandbox(&mut db);
    assert_eq!(stored.version, 0);
    assert_eq!(
        stored.settings,
        sandbox::SandboxSettings {
            linux_sockets: sandbox::LinuxSockets::TcpOnly,
            linux_supervisor: sandbox::LinuxSupervisor::On,
            linux_strict: sandbox::LinuxStrict::Off,
        }
    );
}

#[test]
fn a_saved_setting_reads_back() {
    let (_temp, mut db) = store();
    call(&mut db, |host| settings::save_quit(host, quit(168))).unwrap();
    assert_eq!(read_quit(&mut db), quit(168));
    owner_save(&mut db, |host| sandbox::save_settings(host, chosen(), 0)).unwrap();
    let stored = read_sandbox(&mut db);
    assert_eq!((stored.settings, stored.version), (chosen(), 1));
}

#[test]
fn hours_out_of_range_are_rejected_and_change_nothing() {
    let (_temp, mut db) = store();
    for hours in [0, 169] {
        assert_eq!(
            call(&mut db, |host| settings::save_quit(host, quit(hours))),
            Err(rejected("quit_settings_invalid"))
        );
    }
    assert_eq!(read_quit(&mut db).hours, 24);
}

#[test]
fn a_save_from_an_older_read_is_stale_and_changes_nothing() {
    let (_temp, mut db) = store();
    owner_save(&mut db, |host| sandbox::save_settings(host, chosen(), 0)).unwrap();
    let mut other = chosen();
    other.linux_strict = sandbox::LinuxStrict::Off;
    assert_eq!(
        owner_save(&mut db, |host| sandbox::save_settings(host, other, 0)),
        Err(rejected("stale_revision"))
    );
    assert_eq!(read_sandbox(&mut db).settings, chosen());
}

#[test]
fn an_unreadable_record_reads_as_the_safer_option() {
    let (_temp, mut db) = store();
    for bytes in [
        &b"{"[..],
        br#"{"on_quit":"keep_running","left_running":"never","hours":0}"#,
    ] {
        seed(&mut db, QUIT_KEY, bytes);
        assert_eq!(read_quit(&mut db).on_quit, settings::OnQuit::Stop);
    }
    let strictest = sandbox::SandboxSettings {
        linux_sockets: sandbox::LinuxSockets::Refuse,
        linux_supervisor: sandbox::LinuxSupervisor::On,
        linux_strict: sandbox::LinuxStrict::On,
    };
    seed(&mut db, SANDBOX_KEY, b"not json");
    assert_eq!(read_sandbox(&mut db).settings, strictest);
    seed(
        &mut db,
        SANDBOX_KEY,
        br#"{"settings":{"linux_sockets":"open","linux_supervisor":"off"},"version":4}"#,
    );
    let stored = read_sandbox(&mut db);
    assert_eq!(
        stored.settings,
        sandbox::SandboxSettings {
            linux_supervisor: sandbox::LinuxSupervisor::Off,
            ..strictest
        }
    );
    assert_eq!(stored.version, 4);
    owner_save(&mut db, |host| sandbox::save_settings(host, chosen(), 4)).unwrap();
    assert_eq!(read_sandbox(&mut db).settings, chosen());
}

#[test]
fn no_bundled_plugin_can_name_the_hosts_namespace() {
    assert!(
        BUNDLED_GRANTS
            .iter()
            .all(|grant| grant.plugin != kernel_storage::namespace::HOST)
    );
    assert!(!kernel_plugin_host::manifest::is_plugin_id(
        kernel_storage::namespace::HOST
    ));
}

#[test]
fn both_notifications_are_on_until_saved_and_a_saved_choice_reads_back() {
    let (_temp, mut db) = store();
    let read = |db: &mut Connection| call(db, |host| sdk::settings::notify(host)).unwrap();
    assert_eq!(
        read(&mut db),
        sdk::settings::NotifySettings {
            questions: true,
            finished: true,
        }
    );
    let chosen = sdk::settings::NotifySettings {
        questions: false,
        finished: true,
    };
    call(&mut db, |host| sdk::settings::save_notify(host, chosen)).unwrap();
    assert_eq!(read(&mut db), chosen);
}

/// Every verb declared ahead of its leaf: the plugin that calls it, its name and an input.
const UNBUILT: [(&str, &str, &str); 7] = [
    ("screen", "settings.plugin_review", "{}"),
    (
        "settings-ui",
        "app_settings.save_when_off",
        r#"{"when_off":"stop_runs"}"#,
    ),
    (
        "settings-ui",
        "app_settings.trust_plugin",
        r#"{"id":"mine","sha256":"00"}"#,
    ),
    (
        "settings-ui",
        "app_settings.remove_plugin",
        r#"{"id":"mine"}"#,
    ),
    ("settings-ui", "app_settings.lock_advanced", "{}"),
    (
        "settings-ui",
        "app_settings.unlock_essential",
        r#"{"on":true}"#,
    ),
    ("screen", "update.restart_engine", "{}"),
];

/// The verbs of [`UNBUILT`] the owner confirms.
const UNBUILT_CONFIRMED: [&str; 4] = [
    "app_settings.trust_plugin",
    "app_settings.remove_plugin",
    "app_settings.unlock_essential",
    "update.restart_engine",
];

/// A test grant table: the app settings plugin serving its namespace and a screen holding
/// the permissions the settings screen holds for these verbs. Output: the table.
fn unbuilt_grants() -> &'static Grants {
    Box::leak(Box::new(
        Grants::new_serving(
            &[
                (
                    "app-settings",
                    Tier::T2,
                    &["settings.write", "update.write"],
                ),
                (
                    PLUGIN,
                    Tier::T3,
                    &["app_settings.write", "settings.read", "update.apply"],
                ),
                (
                    "settings-ui",
                    Tier::T3,
                    &["app_settings.write", "settings.read", "update.apply"],
                ),
            ],
            &[("app_settings", "app-settings")],
            &PERMISSIONS,
        )
        .unwrap(),
    ))
}

#[test]
fn a_verb_ahead_of_its_leaf_answers_absent_once_the_owner_confirmed_it() {
    let root = tempfile::tempdir().unwrap();
    let writer = crate::store::open(root.path()).unwrap();
    let dispatch = Dispatch::new(
        root.path().to_path_buf(),
        unbuilt_grants(),
        HostSwitches::load(&writer),
        writer,
        Arc::new(Serving::new()),
    );
    let call = |plugin, capability, input: &str, confirmed| -> Value {
        let phase = Phase::Act;
        let reply = dispatch.call(plugin, phase, capability, input.as_bytes(), confirmed);
        serde_json::from_slice(&reply).unwrap()
    };
    let absent = json!({"refusal":{"kind":"failed","code":"cap_provider_absent"}});
    let needs_owner = json!({"refusal":{"kind":"failed","code":"capability_needs_owner"}});
    for (plugin, capability, input) in UNBUILT {
        let confirmed = UNBUILT_CONFIRMED.contains(&capability).then(|| {
            assert_eq!(
                call(plugin, capability, input, None),
                needs_owner,
                "{capability}"
            );
            let mut table = Confirms::default();
            let bytes = input.as_bytes();
            table
                .mint(b"token", b"session", capability, bytes, 1)
                .unwrap();
            table
                .spend(b"token", b"session", capability, bytes, 2)
                .unwrap()
        });
        assert_eq!(
            call(plugin, capability, input, confirmed),
            absent,
            "{capability}"
        );
    }
}
