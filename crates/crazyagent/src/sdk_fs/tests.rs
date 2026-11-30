use super::{FsCaps, found_with};
use crate::engine::EngineError;
use crate::projects_home::HomeWatch;
use crate::sdk_projects::PROJECTS_PLUGIN;
use crate::sdk_slice::{CallRecord, EngineRefusals, bundled_grants};
use bus_gateway::{AllOn, Gateway, Grants};
use crazyagent_plugin_projects as projects;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_plugin_host::permission::{BundledGrant, Tier};
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::fs;
use sdk_host::{Bound, Providers};
use std::cell::Cell;
use std::path::PathBuf;

/// An in-memory store with every table the engine opens. Output: the connection.
fn engine_store() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    crate::storage::initialize_authority_schemas(&db).unwrap();
    crate::state_log::fence::seed(&db);
    db
}

/// A canonical projects home holding the given folders. Input: the folder names. Output:
/// the temp guard and the home.
fn home_with(folders: &[&str]) -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(temp.path()).unwrap().join("home");
    std::fs::create_dir(&home).unwrap();
    for folder in folders {
        std::fs::create_dir(home.join(folder)).unwrap();
    }
    (temp, home)
}

/// Reads the folders through the bundled projects plugin with the bundled grants. Inputs:
/// the provider. Output: the folder names or the engine error.
fn through(provider: &FsCaps<'_>) -> Result<Vec<String>, EngineError> {
    let mut db = engine_store();
    let tx = db.transaction().unwrap();
    found_with(
        projects::found_folders,
        bundled_grants(),
        &AllOn,
        &EngineRefusals::new(),
        &tx,
        provider,
    )
}

/// The projects plugin reads the live watch's folders through the gateway, a folder made
/// after the watch started included.
#[test]
fn found_folders_through_the_plugin_are_the_watch_folders() {
    let (_temp, home) = home_with(&["alpha", "beta"]);
    let watch = HomeWatch::start(&home).unwrap();
    std::fs::create_dir(home.join("gamma")).unwrap();
    let found = through(&FsCaps::new(Some(&watch), Some(&home))).unwrap();
    assert_eq!(found, ["alpha", "beta", "gamma"]);
}

/// With no live watch the provider scans the saved home; a gone home reads no folders.
#[test]
fn found_folders_without_a_watch_scan_the_saved_home() {
    let (_temp, home) = home_with(&["alpha"]);
    assert_eq!(through(&FsCaps::new(None, Some(&home))).unwrap(), ["alpha"]);
    let gone = home.join("absent");
    assert!(through(&FsCaps::new(None, Some(&gone))).unwrap().is_empty());
}

/// With no saved home the provider refuses with `fs_home_unset` and the read lists nothing.
#[test]
fn found_folders_with_no_saved_home_list_nothing() {
    let provider = FsCaps::new(None, None);
    assert_eq!(
        fs::Provide::watch_home(&provider, PROJECTS_PLUGIN),
        Err(Refusal::Failed {
            code: "fs_home_unset".to_owned()
        })
    );
    assert!(through(&provider).unwrap().is_empty());
}

/// The projects plugin without the `fs.watch` grant is refused `NotGranted` by the
/// gateway, and the engine read reports `plugin_call_refused`.
#[test]
fn a_projects_plugin_without_fs_watch_is_not_granted() {
    static UNGRANTED: [BundledGrant; 1] = [BundledGrant {
        plugin: "projects",
        tier: Tier::T1,
        permissions: &["project_rows.read"],
        essential: true,
        capabilities: &["projects"],
    }];
    let grants = Grants::from_table(&UNGRANTED, &PERMISSIONS).unwrap();
    let (_temp, home) = home_with(&["alpha"]);
    let provider = FsCaps::new(None, Some(&home));
    let refusals = EngineRefusals::new();
    let record = CallRecord {
        sink: &refusals,
        refused: Cell::new(false),
    };
    let gateway = Gateway::new(&grants, &record, &AllOn);
    let mut db = engine_store();
    let tx = db.transaction().unwrap();
    let editor = crate::sdk_editor::EditorCaps::unregistered(&tx);
    let providers = Providers {
        editor: &editor,
        fs: &provider,
        net: &crate::security_caps::Absent,
        process: &crate::sdk_install::InstallCaps::UNREGISTERED,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        update: &crate::security_caps::Absent,
    };
    let host = Bound::new(gateway.bind(PROJECTS_PLUGIN), &providers);
    assert!(matches!(
        projects::found_folders(&host),
        Err(Refusal::NotGranted { .. })
    ));
    assert_eq!(
        found_with(
            projects::found_folders,
            &grants,
            &AllOn,
            &refusals,
            &tx,
            &provider
        ),
        Err(EngineError("plugin_call_refused".to_owned()))
    );
}

/// A found-folders entry that answers a plain name and a parent-relative one without
/// calling the host. Input: the host. Output: the two names.
fn escaping(_: &dyn sdk::Host) -> Result<fs::HomeFolders, Refusal> {
    answering(&["ok", "../x"])
}

/// A found-folders answer of the given names. Input: the names. Output: the answer.
fn answering(names: &[&str]) -> Result<fs::HomeFolders, Refusal> {
    Ok(fs::HomeFolders {
        generation: 1,
        folders: names.iter().map(|name| (*name).to_owned()).collect(),
        readable: true,
    })
}

/// A plugin answer holding a name that is not one plain path part is invalid, so the
/// engine never joins it to the home.
#[test]
fn a_plugin_folder_name_outside_the_home_is_invalid() {
    let (_temp, home) = home_with(&["ok"]);
    let mut db = engine_store();
    let tx = db.transaction().unwrap();
    assert_eq!(
        found_with(
            escaping,
            bundled_grants(),
            &AllOn,
            &EngineRefusals::new(),
            &tx,
            &FsCaps::new(None, Some(&home)),
        ),
        Err(EngineError("plugin_call_invalid".to_owned()))
    );
}

/// A found-folders entry that answers a drive-relative name without calling the host.
/// Input: the host. Output: the name.
#[cfg(windows)]
fn drive_relative(_: &dyn sdk::Host) -> Result<fs::HomeFolders, Refusal> {
    answering(&["C:x"])
}

/// On Windows a name holding `:` is invalid: joined to the home, `C:x` would replace it
/// with a path on drive C.
#[cfg(windows)]
#[test]
fn a_drive_relative_folder_name_is_invalid_on_windows() {
    let (_temp, home) = home_with(&["ok"]);
    let mut db = engine_store();
    let tx = db.transaction().unwrap();
    assert_eq!(
        found_with(
            drive_relative,
            bundled_grants(),
            &AllOn,
            &EngineRefusals::new(),
            &tx,
            &FsCaps::new(None, Some(&home)),
        ),
        Err(EngineError("plugin_call_invalid".to_owned()))
    );
}

/// The names `p0000`, `p0001`, ... up to the count, in name order. Input: the count.
/// Output: the names.
fn numbered(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("p{n:04}")).collect()
}

/// More folders than one SDK list holds, 65, read through the plugin with a live watch
/// list every one of them in name order.
#[test]
fn sixty_five_folders_through_the_plugin_list_all_of_them() {
    let names = numbered(65);
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let (_temp, home) = home_with(&refs);
    let watch = HomeWatch::start(&home).unwrap();
    let found = through(&FsCaps::new(Some(&watch), Some(&home))).unwrap();
    assert_eq!(found, names);
}

/// A home of 512 folders, the watch's cap, read through the plugin with a live watch,
/// lists all 512 in name order.
#[test]
fn a_full_home_of_512_folders_through_the_plugin_lists_all_of_them() {
    let names = numbered(512);
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let (_temp, home) = home_with(&refs);
    let watch = HomeWatch::start(&home).unwrap();
    let found = through(&FsCaps::new(Some(&watch), Some(&home))).unwrap();
    assert_eq!(found, names);
}

/// A home of 513 folders, one past the watch's cap, read through the plugin with a live
/// watch, lists the first 512 in name order.
#[test]
fn a_home_of_513_folders_through_the_plugin_lists_the_first_512() {
    let names = numbered(513);
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let (_temp, home) = home_with(&refs);
    let watch = HomeWatch::start(&home).unwrap();
    let found = through(&FsCaps::new(Some(&watch), Some(&home))).unwrap();
    assert_eq!(found, names[..512]);
}
