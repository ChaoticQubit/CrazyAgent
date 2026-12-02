use super::{MoveCaps, hold_ticket, move_with};
use crate::engine::EngineError;
use crate::protocol::ProjectId;
use crate::sdk_slice::{EngineRefusals, bundled_grants};
use bus_gateway::{AllOn, Grants};
use crazyagent_plugin_projects as projects;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_plugin_host::permission::{BundledGrant, Tier};
use rusqlite::{Connection, params};
use sdk::Refusal;
use sdk::generated::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Keeps the rows that hold the process-wide move ticket from running at once.
static ONE_TICKET: Mutex<()> = Mutex::new(());

const PROJECT: &str = "app";

/// A projects home and a project folder beside it holding one marker file, with an engine
/// store that saved the home. Output: the temp guard, the store, the home and the folder.
struct Case {
    _temp: tempfile::TempDir,
    db: Connection,
    home: PathBuf,
    origin: PathBuf,
}

impl Case {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let home = root.join("home");
        let origin = root.join("work").join(PROJECT);
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir_all(&origin).unwrap();
        std::fs::write(origin.join("marker"), "kept").unwrap();
        let db = Connection::open_in_memory().unwrap();
        crate::storage::initialize_authority_schemas(&db).unwrap();
        crate::state_log::fence::seed(&db);
        crate::projects_home::save(&db, &home).unwrap();
        Self {
            _temp: temp,
            db,
            home,
            origin,
        }
    }
    /// Records the engine's pending move of the project into `target`. Input: the target.
    fn pending(&self, target: &Path) {
        self.db
            .execute(
                "INSERT INTO projects_home_project_move VALUES (1,'r1',7,?1,?2,?3,'move')",
                params![
                    PROJECT,
                    self.origin.to_str().unwrap(),
                    target.to_str().unwrap()
                ],
            )
            .unwrap();
    }

    fn untouched(&self) -> bool {
        std::fs::read_to_string(self.origin.join("marker")).is_ok_and(|text| text == "kept")
    }

    fn call(&self, name: &str) -> Result<fs::Moved, Refusal> {
        fs::Provide::move_project(
            &MoveCaps::new(&self.db),
            crate::sdk_projects::PROJECTS_PLUGIN,
            PROJECT.to_owned(),
            name.to_owned(),
        )
    }
}

fn project() -> ProjectId {
    ProjectId::new(PROJECT).unwrap()
}

fn scope() -> Refusal {
    Refusal::Rejected {
        code: "fs_scope".to_owned(),
    }
}

/// The provider of rows the plugin must refuse before any host call.
struct Unreached;

impl fs::Provide for Unreached {
    fn watch_home(
        &self,
        caller: &'static str,
        _: Option<String>,
        _: u16,
    ) -> Result<fs::HomeFolders, Refusal> {
        panic!("the fs provider was reached by {caller}");
    }

    fn move_project(
        &self,
        caller: &'static str,
        _: String,
        _: String,
    ) -> Result<fs::Moved, Refusal> {
        panic!("the fs provider was reached by {caller}");
    }

    fn move_home(&self, caller: &'static str, _: fs::Pick) -> Result<fs::HomeMoved, Refusal> {
        panic!("the fs provider was reached by {caller}");
    }
}

#[test]
fn the_planned_move_with_its_ticket_moves_the_folder_into_the_home() {
    let _one = ONE_TICKET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let case = Case::new();
    let target = case.home.join(PROJECT);
    case.pending(&target);
    let _ticket = hold_ticket(&project(), &target);
    assert_eq!(
        case.call(PROJECT),
        Ok(fs::Moved {
            name: PROJECT.to_owned()
        })
    );
    assert!(std::fs::read_to_string(target.join("marker")).is_ok_and(|text| text == "kept"));
    assert!(std::fs::symlink_metadata(&case.origin).is_err());
}

#[test]
fn a_project_with_no_pending_move_is_refused() {
    let _one = ONE_TICKET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let case = Case::new();
    let _ticket = hold_ticket(&project(), &case.home.join(PROJECT));
    assert_eq!(case.call(PROJECT), Err(scope()));
    assert!(case.untouched());
}

#[test]
fn a_name_other_than_the_pending_target_is_refused() {
    let _one = ONE_TICKET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let case = Case::new();
    let target = case.home.join(PROJECT);
    case.pending(&target);
    let _ticket = hold_ticket(&project(), &target);
    assert_eq!(case.call("other"), Err(scope()));
    assert!(case.untouched());
    assert!(std::fs::symlink_metadata(case.home.join("other")).is_err());
}

#[test]
fn a_pending_move_with_no_ticket_is_refused() {
    let _one = ONE_TICKET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let case = Case::new();
    case.pending(&case.home.join(PROJECT));
    assert_eq!(case.call(PROJECT), Err(scope()));
    assert!(case.untouched());
}

#[test]
fn a_ticket_dropped_by_a_panic_lets_no_later_call_move() {
    let _one = ONE_TICKET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let case = Case::new();
    let target = case.home.join(PROJECT);
    case.pending(&target);
    let unwound = std::panic::catch_unwind(|| {
        let _ticket = hold_ticket(&project(), &target);
        panic!("the move stops after its ticket is set");
    });
    assert!(unwound.is_err());
    assert_eq!(case.call(PROJECT), Err(scope()));
    assert!(case.untouched());
}

#[test]
fn a_move_with_no_saved_home_is_refused_as_home_unset() {
    let _one = ONE_TICKET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let case = Case::new();
    let target = case.home.join(PROJECT);
    case.pending(&target);
    case.db.execute("DELETE FROM projects_home", []).unwrap();
    let _ticket = hold_ticket(&project(), &target);
    assert_eq!(
        case.call(PROJECT),
        Err(Refusal::Failed {
            code: "fs_home_unset".to_owned()
        })
    );
    assert!(case.untouched());
}

#[test]
fn a_plugin_with_no_move_grant_is_refused_by_the_gateway() {
    let _one = ONE_TICKET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    static UNGRANTED: [BundledGrant; 1] = [BundledGrant {
        plugin: "projects",
        tier: Tier::T1,
        permissions: &["fs.watch", "project_rows.read"],
        essential: true,
        capabilities: &["projects"],
        subscribes: &[],
    }];
    let grants = Grants::from_table(&UNGRANTED, &PERMISSIONS).unwrap();
    let moved = move_with(
        projects::move_project,
        &grants,
        &AllOn,
        &EngineRefusals::new(),
        &Unreached,
        &project(),
        PROJECT,
    );
    assert_eq!(moved, Err(EngineError("plugin_call_refused".to_owned())));
}

#[test]
fn the_plugin_refuses_a_bad_name_before_any_host_call() {
    let _one = ONE_TICKET
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for name in ["", "..", ".x", "a/b", "a\\b"] {
        let moved = move_with(
            projects::move_project,
            bundled_grants(),
            &AllOn,
            &EngineRefusals::new(),
            &Unreached,
            &project(),
            name,
        );
        assert_eq!(moved, Err(EngineError("fs_scope".to_owned())), "{name:?}");
    }
}
