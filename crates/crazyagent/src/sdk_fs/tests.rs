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
use std::path::{Path, PathBuf};

/// An in-memory store with every table the engine opens, the event log and the emit
/// budget included. Output: the connection.
fn engine_store() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    crate::storage::initialize_authority_schemas(&db).unwrap();
    crate::state_log::fence::seed(&db);
    crate::state_log::initialize(&db).unwrap();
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
        fs::Provide::watch_home(&provider, PROJECTS_PLUGIN, None, 64),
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
        subscribes: &[],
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
        context_rows: &crate::security_caps::Absent,
        editor: &editor,
        events: &crate::security_caps::Absent,
        fs: &provider,
        model_rows: &crate::security_caps::Absent,
        net: &crate::security_caps::Absent,
        process: &crate::sdk_install::InstallCaps::UNREGISTERED,
        message_rows: &crate::security_caps::Absent,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        storage: &crate::security_caps::Absent,
        update: &crate::security_caps::Absent,
        workflow_graphs: &crate::security_caps::Absent,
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
        more: false,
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

/// An `fs.watch_home` provider over a live watch that makes one new folder and rescans
/// before each of its first `bumps` later-page calls, so the list's generation moves
/// between pages.
struct Moving<'w> {
    inner: FsCaps<'w>,
    watch: &'w HomeWatch,
    home: &'w Path,
    bumps: u32,
    made: Cell<u32>,
}

impl fs::Provide for Moving<'_> {
    fn watch_home(
        &self,
        caller: &'static str,
        after: Option<String>,
        limit: u16,
    ) -> Result<fs::HomeFolders, Refusal> {
        if after.is_some() && self.made.get() < self.bumps {
            std::fs::create_dir(self.home.join(format!("zz{}", self.made.get()))).unwrap();
            self.watch.refresh();
            self.made.set(self.made.get() + 1);
        }
        fs::Provide::watch_home(&self.inner, caller, after, limit)
    }

    fn move_project(
        &self,
        caller: &'static str,
        _: String,
        _: String,
    ) -> Result<fs::Moved, Refusal> {
        panic!("the fs provider was asked to move by {caller}");
    }

    fn move_home(&self, caller: &'static str, _: fs::Pick) -> Result<fs::HomeMoved, Refusal> {
        panic!("the fs provider was asked to move the home by {caller}");
    }
}

/// Reads through the plugin with a provider whose generation moves `bumps` times between
/// pages, over 65 folders. Input: the bumps. Output: the read and the folders made.
fn moving_read(bumps: u32) -> (Result<Vec<String>, EngineError>, u32) {
    let names = numbered(65);
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let (_temp, home) = home_with(&refs);
    let watch = HomeWatch::start(&home).unwrap();
    let provider = Moving {
        inner: FsCaps::new(Some(&watch), Some(&home)),
        watch: &watch,
        home: &home,
        bumps,
        made: Cell::new(0),
    };
    let mut db = engine_store();
    let tx = db.transaction().unwrap();
    let read = found_with(
        projects::found_folders,
        bundled_grants(),
        &AllOn,
        &EngineRefusals::new(),
        &tx,
        &provider,
    );
    (read, provider.made.get())
}

/// A generation change between pages restarts the read once, which lists the folder that
/// moved it.
#[test]
fn a_list_that_moves_between_pages_is_read_again_once() {
    let (read, made) = moving_read(1);
    assert_eq!(made, 1);
    let mut expected = numbered(65);
    expected.push("zz0".to_owned());
    assert_eq!(read.unwrap(), expected);
}

/// A list that moves between pages in both passes is invalid.
#[test]
fn a_list_that_moves_in_both_passes_is_invalid() {
    let (read, made) = moving_read(u32::MAX);
    assert_eq!(made, 2);
    assert_eq!(read, Err(EngineError("plugin_call_invalid".to_owned())));
}

/// A home folder the plugin answer could not carry is left out of the scan, so the rest of
/// the home still lists through the plugin.
#[cfg(unix)]
#[test]
fn a_folder_with_a_backslash_is_left_out_and_the_rest_lists() {
    let (_temp, home) = home_with(&["good", "a\\b"]);
    let watch = HomeWatch::start(&home).unwrap();
    let found = through(&FsCaps::new(Some(&watch), Some(&home))).unwrap();
    assert_eq!(found, vec!["good".to_owned()]);
}

/// The home-folders gateway carries the engine's emit sink in read mode, and the bundled
/// projects plugin emits nothing on base: a found-folders read logs no event, so the log,
/// made on the first append, holds no row or is not made, and counts no emit budget.
#[test]
fn a_found_folders_read_through_the_plugin_logs_nothing() {
    let (_temp, home) = home_with(&["alpha"]);
    let mut db = engine_store();
    let tx = db.transaction().unwrap();
    let found = found_with(
        projects::found_folders,
        bundled_grants(),
        &AllOn,
        &EngineRefusals::new(),
        &tx,
        &FsCaps::new(None, Some(&home)),
    )
    .unwrap();
    assert_eq!(found, ["alpha"]);
    tx.commit().unwrap();
    let made: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='state_log')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let logged: i64 = match made {
        true => db
            .query_row("SELECT count(*) FROM state_log", [], |row| row.get(0))
            .unwrap(),
        false => 0,
    };
    let counted: i64 = db
        .query_row("SELECT count(*) FROM plugin_emit_minutes", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!((logged, counted), (0, 0));
}
