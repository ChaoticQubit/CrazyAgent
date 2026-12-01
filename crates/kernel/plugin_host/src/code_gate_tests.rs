use rusqlite::Connection;

use crate::code_gate::{self, CodeSource};
use crate::manifest;
use crate::problem::Problem;
use crate::store::initialize;
use crate::store_log::{Event, apply};

/// An open plugin store. Output: the store.
fn store() -> Connection {
    let db = Connection::open_in_memory().expect("the store opens");
    initialize(&db).expect("the store tables exist");
    db
}

/// Sets Advanced as a logged switch would. Inputs: the store and the state. Output: none.
fn set(db: &Connection, on: bool) {
    apply(db, &Event::AdvancedSet { on, set_ms: 3 }).expect("the switch applies");
}

/// A wasm manifest that reads. Output: the manifest.
fn wasm_manifest() -> manifest::Manifest {
    manifest::parse(
        "plugin = \"counter\"\ntier = \"t3\"\nkind = \"wasm\"\nversion = 1\npermissions = [\"projects.read\"]\nmodule = \"m.wasm\"\nfiles = [\"m.wasm\"]\n",
    )
    .expect("the wasm manifest reads")
}

#[test]
fn advanced_is_off_until_set_and_follows_the_last_switch() {
    let db = store();
    assert!(!code_gate::advanced_enabled(&db).unwrap());
    set(&db, true);
    assert!(code_gate::advanced_enabled(&db).unwrap());
    set(&db, false);
    assert!(!code_gate::advanced_enabled(&db).unwrap());
}

#[test]
fn load_code_refuses_every_source_while_off() {
    let manifest = wasm_manifest();
    let db = store();
    for source in [
        CodeSource::Bundled,
        CodeSource::Folder,
        CodeSource::Git,
        CodeSource::Project,
    ] {
        let refused = code_gate::load_code(&db, &manifest, source).expect_err("code stays off");
        assert_eq!(
            refused,
            Problem::new("plugin_code_off", None, None),
            "{source:?}"
        );
        assert_eq!(
            refused.message,
            "Code plugins are off. Turn on Advanced in Settings to run them."
        );
    }
}

#[test]
fn load_code_refuses_a_manifest_with_no_code() {
    let setting = manifest::parse(
        "plugin = \"agent-quit\"\ntier = \"t2\"\nkind = \"setting\"\nversion = 1\npermissions = []\n",
    )
    .expect("the setting reads");
    assert_eq!(
        code_gate::load_code(&store(), &setting, CodeSource::Folder).expect_err("no code to load"),
        Problem::new("plugin_manifest_invalid", None, Some("kind"))
    );
}

#[test]
fn off_stops_runtime_and_unloads_code_plugins() {
    let manifest = wasm_manifest();
    let db = store();
    set(&db, true);
    assert_eq!(
        code_gate::load_code(&db, &manifest, CodeSource::Folder).unwrap_err(),
        Problem::new("plugin_code_unloadable", None, None)
    );
    set(&db, false);
    assert_eq!(
        code_gate::load_code(&db, &manifest, CodeSource::Folder).unwrap_err(),
        Problem::new("plugin_code_off", None, None)
    );
}

#[test]
fn advanced_row_is_no_plugin_name() {
    assert!(!crate::embedding::valid_name(code_gate::ADVANCED_ROW));
}

#[test]
fn request_without_proof_refused() {
    let db = store();
    let (refused, captured) =
        crate::store_log::capture(&db, || code_gate::set_advanced(&db, true, None, 4));
    assert_eq!(
        refused.unwrap_err(),
        Problem::new("plugin_owner_proof_refused", None, None)
    );
    assert!(captured.events.is_empty());
    assert!(!code_gate::advanced_enabled(&db).unwrap());
}

#[test]
fn on_takes_a_proof_and_off_takes_none() {
    use kernel_security::owner_proof::Proof;
    let db = store();
    let ((), captured) = crate::store_log::capture(&db, || {
        code_gate::set_advanced(&db, true, Some(Proof::for_rows()), 4).unwrap();
        code_gate::set_advanced(&db, false, None, 5).unwrap();
    });
    assert_eq!(
        captured.events,
        vec![
            Event::AdvancedSet {
                on: true,
                set_ms: 4
            },
            Event::AdvancedSet {
                on: false,
                set_ms: 5
            },
        ]
    );
    assert!(!code_gate::advanced_enabled(&db).unwrap());
}

#[test]
fn off_keeps_approvals_on_again_needs_proof() {
    let db = store();
    let sha = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
    apply(
        &db,
        &Event::CodeApproved {
            plugin: "counter".into(),
            sha256: sha.into(),
            approved_ms: 2,
        },
    )
    .unwrap();
    set(&db, true);
    let ((), _) = crate::store_log::capture(&db, || {
        code_gate::set_advanced(&db, false, None, 6).unwrap();
    });
    let kept: String = db
        .query_row(
            "SELECT sha256 FROM app_plugin_trust WHERE name='code:counter'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, sha);
    let (again, _) = crate::store_log::capture(&db, || code_gate::set_advanced(&db, true, None, 7));
    assert_eq!(
        again.unwrap_err(),
        Problem::new("plugin_owner_proof_refused", None, None)
    );
    assert!(!code_gate::advanced_enabled(&db).unwrap());
}
