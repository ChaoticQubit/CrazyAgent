use super::FsCaps;
use kernel_storage::fs_home::home::{self, MoveMode, ProjectPending};
use kernel_storage::fs_home::ticket::Tickets;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::fs;
use std::fs as disk;
use std::path::{Path, PathBuf};

const PROJECT: &str = "app";

/// A projects home and a project folder beside it holding one marker file, a state store
/// that saved the home, and a ticket table of the row's own.
struct Case {
    _temp: tempfile::TempDir,
    state: Connection,
    home: PathBuf,
    origin: PathBuf,
    tickets: Tickets,
}

impl Case {
    /// A fresh case under a canonical temp root. Output: the case.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = disk::canonicalize(temp.path()).unwrap();
        let home_dir = root.join("home");
        let origin = root.join("work").join(PROJECT);
        disk::create_dir(&home_dir).unwrap();
        disk::create_dir_all(&origin).unwrap();
        disk::write(origin.join("marker"), "kept").unwrap();
        let mut state = Connection::open(root.join("state.sqlite")).unwrap();
        home::initialize(&state).unwrap();
        let tx = state.transaction().unwrap();
        home::set_home(&tx, &home_dir).unwrap();
        tx.commit().unwrap();
        Self {
            _temp: temp,
            state,
            home: home_dir,
            origin,
            tickets: Tickets::new(),
        }
    }

    /// Records the pending move of the project from `origin` into `target` as `mode`.
    /// Inputs: the origin, the target and the mode.
    fn record(&mut self, origin: &Path, target: &Path, mode: MoveMode) {
        let pending = ProjectPending {
            request: "r1".to_owned(),
            exchange: 7,
            project: PROJECT.to_owned(),
            origin: origin.to_path_buf(),
            target: target.to_path_buf(),
            mode,
        };
        let tx = self.state.transaction().unwrap();
        home::record_project_pending(&tx, &pending).unwrap();
        tx.commit().unwrap();
    }

    /// Records the pending move of the case's folder into `target`. Input: the target.
    fn pending(&mut self, target: &Path) {
        let origin = self.origin.clone();
        self.record(&origin, target, MoveMode::Move);
    }

    /// The project's folder in the home. Output: the path.
    fn target(&self) -> PathBuf {
        self.home.join(PROJECT)
    }

    /// Asks the provider to move the project into the home as `name`. Input: the name.
    /// Output: the provider's answer.
    fn call(&self, name: &str) -> Result<fs::Moved, Refusal> {
        let provider = FsCaps::new(&self.state, None, &self.tickets);
        fs::Provide::move_project(&provider, "projects", PROJECT.to_owned(), name.to_owned())
    }
}

/// Whether a folder still holds its marker as written. Input: the folder. Output: the answer.
fn untouched(folder: &Path) -> bool {
    disk::read_to_string(folder.join("marker")).is_ok_and(|text| text == "kept")
}

/// The rejection a provider gives with a code. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// The failure a provider gives with a code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

#[test]
fn the_planned_move_with_its_ticket_moves_the_folder_into_the_home() {
    let mut case = Case::new();
    let target = case.target();
    case.pending(&target);
    let _ticket = case.tickets.hold(PROJECT, &target);
    assert_eq!(
        case.call(PROJECT),
        Ok(fs::Moved {
            name: PROJECT.to_owned()
        }),
        "the planned move with its ticket must land"
    );
    assert!(
        untouched(&target),
        "the folder must arrive whole in the home"
    );
    assert!(
        disk::symlink_metadata(&case.origin).is_err(),
        "the folder must leave its origin"
    );
}

#[test]
fn a_project_with_no_pending_move_is_refused() {
    let case = Case::new();
    let target = case.target();
    let _ticket = case.tickets.hold(PROJECT, &target);
    assert_eq!(
        case.call(PROJECT),
        Err(rejected("fs_scope")),
        "a move with no pending must be refused"
    );
    assert!(untouched(&case.origin), "the origin must stay");
}

#[test]
fn a_name_other_than_the_pending_target_is_refused() {
    let mut case = Case::new();
    let target = case.target();
    case.pending(&target);
    let _ticket = case.tickets.hold(PROJECT, &target);
    assert_eq!(
        case.call("other"),
        Err(rejected("fs_scope")),
        "a name other than the pending target must be refused"
    );
    assert!(untouched(&case.origin), "the origin must stay");
    assert!(
        disk::symlink_metadata(case.home.join("other")).is_err(),
        "nothing may land under the other name"
    );
}

#[test]
fn a_pending_move_with_no_ticket_is_refused() {
    let mut case = Case::new();
    let target = case.target();
    case.pending(&target);
    assert_eq!(
        case.call(PROJECT),
        Err(rejected("fs_scope")),
        "a pending move with no ticket must be refused"
    );
    assert!(untouched(&case.origin), "the origin must stay");
}

#[test]
fn a_ticket_dropped_by_a_panic_lets_no_later_call_move() {
    let mut case = Case::new();
    let target = case.target();
    case.pending(&target);
    let tickets = &case.tickets;
    let unwound = std::panic::catch_unwind(|| {
        let _ticket = tickets.hold(PROJECT, &target);
        panic!("the move stops after its ticket is set");
    });
    assert!(unwound.is_err(), "the holder must have panicked");
    assert_eq!(
        case.call(PROJECT),
        Err(rejected("fs_scope")),
        "a ticket released by the unwind must let no later call move"
    );
    assert!(untouched(&case.origin), "the origin must stay");
}

#[test]
fn a_move_with_no_saved_home_is_refused_as_home_unset() {
    let mut case = Case::new();
    let target = case.target();
    case.pending(&target);
    case.state.execute("DELETE FROM fs_home_saved", []).unwrap();
    let _ticket = case.tickets.hold(PROJECT, &target);
    assert_eq!(
        case.call(PROJECT),
        Err(failed("fs_home_unset")),
        "a move with no saved home must be refused as home unset"
    );
    assert!(untouched(&case.origin), "the origin must stay");
}

#[cfg(unix)]
#[test]
fn a_ticket_held_for_another_spelling_of_the_target_is_refused() {
    let mut case = Case::new();
    let alias = case.home.with_file_name("alias");
    std::os::unix::fs::symlink(&case.home, &alias).unwrap();
    let target = case.target();
    case.pending(&target);
    let _ticket = case.tickets.hold(PROJECT, &alias.join(PROJECT));
    assert_eq!(
        case.call(PROJECT),
        Err(rejected("fs_scope")),
        "a ticket held for a linked spelling of the target must be refused"
    );
    assert!(untouched(&case.origin), "the origin must stay");
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_on_another_volume_is_refused_as_fs_cross_volume() {
    use std::os::unix::fs::MetadataExt;
    let mut case = Case::new();
    let other = tempfile::tempdir_in("/dev/shm").unwrap();
    assert_ne!(
        disk::metadata(other.path()).unwrap().dev(),
        disk::metadata(&case.home).unwrap().dev(),
        "the origin must sit on another volume than the home"
    );
    let origin = other.path().join(PROJECT);
    disk::create_dir(&origin).unwrap();
    disk::write(origin.join("marker"), "kept").unwrap();
    let target = case.target();
    case.record(&origin, &target, MoveMode::Move);
    let _ticket = case.tickets.hold(PROJECT, &target);
    assert_eq!(
        case.call(PROJECT),
        Err(failed("fs_cross_volume")),
        "a folder on another volume must be refused as cross volume"
    );
    assert!(untouched(&origin), "the origin must stay");
    assert!(
        disk::symlink_metadata(&target).is_err(),
        "nothing may land in the home"
    );
}

#[test]
fn a_pending_copy_is_refused_and_the_origin_stays() {
    let mut case = Case::new();
    let origin = case.origin.clone();
    let target = case.target();
    case.record(&origin, &target, MoveMode::Copy);
    let _ticket = case.tickets.hold(PROJECT, &target);
    assert_eq!(
        case.call(PROJECT),
        Err(rejected("fs_scope")),
        "a pending copy must not move the folder"
    );
    assert!(untouched(&case.origin), "the origin must stay");
    assert!(
        disk::symlink_metadata(&target).is_err(),
        "nothing may land in the home"
    );
}

#[test]
fn a_taken_target_name_is_refused_as_fs_exists() {
    let mut case = Case::new();
    let target = case.target();
    disk::create_dir(&target).unwrap();
    case.pending(&target);
    let _ticket = case.tickets.hold(PROJECT, &target);
    assert_eq!(
        case.call(PROJECT),
        Err(rejected("fs_exists")),
        "a target name already taken must be refused as exists"
    );
    assert!(untouched(&case.origin), "the origin must stay");
}
