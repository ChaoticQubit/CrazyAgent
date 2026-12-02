use super::{HomeCaps, home_move_with};
use crate::engine::EngineError;
use crate::sdk_projects::PROJECTS_PLUGIN;
use crate::sdk_slice::{EngineRefusals, bundled_grants};
use bus_gateway::{AllOn, Grants};
use crazyagent_plugin_projects as projects;
use kernel_plugin_host::generated::permissions::PERMISSIONS;
use kernel_plugin_host::permission::{BundledGrant, Tier};
use kernel_storage::fs_home::pick::{PickKind, Picks};
use rusqlite::{Connection, params};
use std::path::{Path, PathBuf};

const EXCHANGE: u64 = 7;
const FOLDERS: [&str; 2] = ["alpha", "beta"];

/// A saved projects home holding two project folders with one marker file each, an empty
/// folder beside it for the new home, and an engine data folder, with an engine store that
/// saved the home.
struct Case {
    _temp: tempfile::TempDir,
    db: Connection,
    #[cfg(unix)]
    root: PathBuf,
    home: PathBuf,
    next: PathBuf,
    engine: PathBuf,
}

impl Case {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let home = root.join("home");
        let next = root.join("next");
        let engine = root.join("engine");
        for name in FOLDERS {
            std::fs::create_dir_all(home.join(name)).unwrap();
            std::fs::write(home.join(name).join("marker"), name).unwrap();
        }
        std::fs::create_dir(&next).unwrap();
        std::fs::create_dir(&engine).unwrap();
        let db = Connection::open_in_memory().unwrap();
        crate::storage::initialize_authority_schemas(&db).unwrap();
        crate::state_log::fence::seed(&db);
        crate::projects_home::save(&db, &home).unwrap();
        Self {
            _temp: temp,
            db,
            #[cfg(unix)]
            root,
            home,
            next,
            engine,
        }
    }
    /// Records the engine's pending home move into `target` under `EXCHANGE`. Input: the
    /// target.
    fn pending(&self, target: &Path) {
        self.db
            .execute(
                "INSERT INTO projects_home_move VALUES (1, 'r1', ?1, ?2, ?3, ?4)",
                params![
                    EXCHANGE as i64,
                    self.home.to_str().unwrap(),
                    target.to_str().unwrap(),
                    serde_json::to_string(&FOLDERS).unwrap()
                ],
            )
            .unwrap();
    }

    /// Calls the projects plugin's home move with the pick `id` from `picks`. Inputs: the
    /// table and the id. Output: the folders moved, or the code.
    fn call(&self, picks: &Picks, id: u64) -> Result<u32, EngineError> {
        home_move_with(
            projects::move_home,
            bundled_grants(),
            &AllOn,
            &EngineRefusals::new(),
            &HomeCaps::new(&self.db, picks, &self.engine),
            id,
        )
    }

    /// Whether every project folder is still whole in the saved home. Output: the answer.
    fn untouched(&self) -> bool {
        FOLDERS.iter().all(|name| {
            std::fs::read_to_string(self.home.join(name).join("marker"))
                .is_ok_and(|text| text == *name)
        })
    }

    /// The names in a folder, sorted. Input: the folder. Output: the names.
    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

/// The refusal every pick that is not this call's own gets.
fn refused() -> EngineError {
    EngineError("fs_pick_refused".to_owned())
}

/// Asserts that a refusal names none of the paths the row uses. Inputs: the result and
/// the paths.
fn names_no_path(result: &Result<u32, EngineError>, paths: &[&Path]) {
    let shown = format!("{result:?}");
    for path in paths {
        let text = path.to_str().unwrap();
        assert!(!shown.contains(text), "{shown} names {text}");
    }
}

#[test]
fn the_planned_home_move_with_its_pick_moves_every_folder() {
    let case = Case::new();
    case.pending(&case.next);
    let picks = Picks::new();
    let held = picks
        .mint(
            PROJECTS_PLUGIN,
            PickKind::HomeTarget,
            EXCHANGE,
            case.next.clone(),
        )
        .unwrap();
    assert_eq!(case.call(&picks, held.id()), Ok(2));
    assert_eq!(Case::names(&case.next), FOLDERS.to_vec());
    for name in FOLDERS {
        assert!(
            std::fs::read_to_string(case.next.join(name).join("marker"))
                .is_ok_and(|text| text == name)
        );
    }
    assert!(Case::names(&case.home).is_empty());
}

#[test]
fn a_pick_that_is_not_this_calls_own_is_refused_before_any_disk_work_and_names_no_path() {
    for case_name in ["foreign", "used", "ended", "other exchange", "unknown"] {
        let case = Case::new();
        case.pending(&case.next);
        let picks = Picks::new();
        let id = match case_name {
            "foreign" => {
                let held = picks
                    .mint("other", PickKind::HomeTarget, EXCHANGE, case.next.clone())
                    .unwrap();
                let id = held.id();
                std::mem::forget(held);
                id
            }
            "used" => {
                let held = picks
                    .mint(
                        PROJECTS_PLUGIN,
                        PickKind::HomeTarget,
                        EXCHANGE,
                        case.next.clone(),
                    )
                    .unwrap();
                let id = held.id();
                assert!(
                    picks
                        .take(PROJECTS_PLUGIN, id, PickKind::HomeTarget, EXCHANGE)
                        .is_ok()
                );
                std::mem::forget(held);
                id
            }
            "ended" => picks
                .mint(
                    PROJECTS_PLUGIN,
                    PickKind::HomeTarget,
                    EXCHANGE,
                    case.next.clone(),
                )
                .unwrap()
                .id(),
            "other exchange" => {
                let held = picks
                    .mint(
                        PROJECTS_PLUGIN,
                        PickKind::HomeTarget,
                        EXCHANGE + 1,
                        case.next.clone(),
                    )
                    .unwrap();
                let id = held.id();
                std::mem::forget(held);
                id
            }
            _ => 99,
        };
        let moved = case.call(&picks, id);
        assert_eq!(moved, Err(refused()), "{case_name}");
        names_no_path(&moved, &[&case.next, &case.home]);
        assert!(case.untouched(), "{case_name}: the home is untouched");
        assert!(
            Case::names(&case.next).is_empty(),
            "{case_name}: nothing landed"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_link_swapped_in_for_the_picked_folder_after_the_mint_is_refused_and_never_written_through() {
    let case = Case::new();
    case.pending(&case.next);
    let picks = Picks::new();
    let held = picks
        .mint(
            PROJECTS_PLUGIN,
            PickKind::HomeTarget,
            EXCHANGE,
            case.next.clone(),
        )
        .unwrap();
    let elsewhere = case.root.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::rename(&case.next, case.root.join("away")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &case.next).unwrap();
    let moved = case.call(&picks, held.id());
    assert_eq!(moved, Err(EngineError("fs_link".to_owned())));
    names_no_path(&moved, &[&case.next, &elsewhere]);
    assert!(
        Case::names(&elsewhere).is_empty(),
        "nothing went through the link"
    );
    assert!(case.untouched());
}

/// Calls the home move with a pick of `target` and asserts the use-time scope refusal,
/// no path in it and the home untouched. Inputs: the case and the target.
#[cfg(unix)]
fn refused_at_use(case: &Case, target: &Path) {
    case.pending(target);
    let picks = Picks::new();
    let held = picks
        .mint(
            PROJECTS_PLUGIN,
            PickKind::HomeTarget,
            EXCHANGE,
            target.to_path_buf(),
        )
        .unwrap();
    let moved = case.call(&picks, held.id());
    assert_eq!(moved, Err(EngineError("fs_scope".to_owned())));
    names_no_path(&moved, &[target]);
    assert!(case.untouched(), "the home is untouched");
}

#[cfg(unix)]
#[test]
fn a_picked_folder_inside_the_engine_data_is_refused_at_use() {
    let case = Case::new();
    let inside_engine = case.engine.join("inner");
    std::fs::create_dir(&inside_engine).unwrap();
    refused_at_use(&case, &inside_engine);
    assert!(Case::names(&inside_engine).is_empty());
}

#[cfg(unix)]
#[test]
fn a_picked_folder_that_is_the_home_itself_is_refused_at_use() {
    let case = Case::new();
    let home = case.home.clone();
    refused_at_use(&case, &home);
}

#[cfg(unix)]
#[test]
fn a_picked_folder_inside_the_home_is_refused_at_use() {
    let case = Case::new();
    let inside_home = case.home.join("inner");
    std::fs::create_dir(&inside_home).unwrap();
    refused_at_use(&case, &inside_home);
}

#[cfg(unix)]
#[test]
fn a_picked_folder_holding_the_home_is_refused_at_use() {
    let case = Case::new();
    let root = case.root.clone();
    refused_at_use(&case, &root);
}

#[cfg(unix)]
#[test]
fn a_new_home_that_refuses_writes_is_refused_as_permission_denied_with_nothing_moved() {
    use std::os::unix::fs::PermissionsExt;
    let case = Case::new();
    case.pending(&case.next);
    std::fs::set_permissions(&case.next, std::fs::Permissions::from_mode(0o555)).unwrap();
    let picks = Picks::new();
    let held = picks
        .mint(
            PROJECTS_PLUGIN,
            PickKind::HomeTarget,
            EXCHANGE,
            case.next.clone(),
        )
        .unwrap();
    let moved = case.call(&picks, held.id());
    std::fs::set_permissions(&case.next, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(moved, Err(EngineError("home_permission_denied".to_owned())));
    names_no_path(&moved, &[&case.next, &case.home]);
    assert!(case.untouched());
    assert!(Case::names(&case.next).is_empty());
}

#[test]
fn every_code_the_home_move_can_return_passes_the_engine_edge() {
    const INTERNAL: [&str; 3] = [
        "home_add_cancelled",
        "home_add_interrupted",
        "home_move_source_left",
    ];
    let sources = [
        include_str!("../projects_home/intake.rs"),
        include_str!("../projects_home/icloud.rs"),
        include_str!("../projects_home/copy_at.rs"),
    ];
    let mut missing = Vec::new();
    for source in sources {
        for (at, _) in source.match_indices("\"home_") {
            let code: String = source[at + 1..]
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || *c == '_')
                .collect();
            let whole = source[at + 1 + code.len()..].starts_with('"');
            if whole
                && code.len() > "home_".len()
                && !INTERNAL.contains(&code.as_str())
                && !super::HOME_MOVE_CODES.contains(&code.as_str())
                && !missing.contains(&code)
            {
                missing.push(code);
            }
        }
    }
    missing.sort();
    assert_eq!(
        missing,
        Vec::<String>::new(),
        "codes the engine edge would turn into plugin_call_invalid"
    );
}

#[test]
fn a_plugin_with_no_move_grant_is_refused_by_the_gateway() {
    static UNGRANTED: [BundledGrant; 1] = [BundledGrant {
        plugin: "projects",
        tier: Tier::T1,
        permissions: &["fs.watch", "project_rows.read"],
        essential: true,
        capabilities: &["projects"],
        subscribes: &[],
    }];
    let case = Case::new();
    case.pending(&case.next);
    let picks = Picks::new();
    let held = picks
        .mint(
            PROJECTS_PLUGIN,
            PickKind::HomeTarget,
            EXCHANGE,
            case.next.clone(),
        )
        .unwrap();
    let grants = Grants::from_table(&UNGRANTED, &PERMISSIONS).unwrap();
    let moved = home_move_with(
        projects::move_home,
        &grants,
        &AllOn,
        &EngineRefusals::new(),
        &HomeCaps::new(&case.db, &picks, &case.engine),
        held.id(),
    );
    assert_eq!(moved, Err(EngineError("plugin_call_refused".to_owned())));
    assert!(case.untouched());
}

#[cfg(target_os = "linux")]
#[test]
fn a_home_move_to_another_volume_copies_every_folder_through_the_plugin() {
    use std::os::unix::fs::MetadataExt;
    let case = Case::new();
    let volume = tempfile::tempdir_in("/dev/shm").unwrap();
    let next = std::fs::canonicalize(volume.path()).unwrap().join("next");
    std::fs::create_dir(&next).unwrap();
    assert_ne!(
        std::fs::metadata(&next).unwrap().dev(),
        std::fs::metadata(&case.home).unwrap().dev(),
        "the new home sits on another volume"
    );
    case.pending(&next);
    let picks = Picks::new();
    let held = picks
        .mint(
            PROJECTS_PLUGIN,
            PickKind::HomeTarget,
            EXCHANGE,
            next.clone(),
        )
        .unwrap();
    assert_eq!(case.call(&picks, held.id()), Ok(2));
    assert_eq!(Case::names(&next), FOLDERS.to_vec());
    assert!(
        Case::names(&next)
            .iter()
            .all(|name| !name.starts_with(".crazyagent-adding-")),
        "no staging is left"
    );
    assert!(Case::names(&case.home).is_empty());
}

#[cfg(windows)]
#[test]
fn a_home_move_to_another_drive_is_refused_on_windows_with_nothing_moved() {
    let case = Case::new();
    let volume = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let next = volume.path().join("next");
    std::fs::create_dir(&next).unwrap();
    let drive = |path: &Path| {
        path.components()
            .next()
            .map(|part| part.as_os_str().to_owned())
    };
    assert_ne!(
        drive(&next),
        drive(&case.home),
        "the new home sits on another drive"
    );
    case.pending(&next);
    let picks = Picks::new();
    let held = picks
        .mint(
            PROJECTS_PLUGIN,
            PickKind::HomeTarget,
            EXCHANGE,
            next.clone(),
        )
        .unwrap();
    assert_eq!(
        case.call(&picks, held.id()),
        Err(EngineError("home_move_other_drive".to_owned()))
    );
    assert!(case.untouched());
    assert!(Case::names(&next).is_empty());
}
