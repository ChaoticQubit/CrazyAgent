use super::FsCaps;
use kernel_storage::fs_home::home::{self, PendingHome};
use kernel_storage::fs_home::pick::{PickHeld, PickKind, Picks};
use kernel_storage::fs_home::ticket::Tickets;
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::fs;
use std::fs as disk;
use std::path::{Path, PathBuf};

const EXCHANGE: u64 = 7;
const FOLDERS: [&str; 2] = ["alpha", "beta"];
const CALLER: &str = "projects";

/// A saved projects home holding two project folders with one marker file each, an empty
/// new home beside it and a state root holding the state store that saved the home, all in
/// a fresh canonical temp folder, with a ticket table of the row's own.
struct Case {
    _temp: tempfile::TempDir,
    root: PathBuf,
    state: Connection,
    home: PathBuf,
    next: PathBuf,
    stateroot: PathBuf,
    tickets: Tickets,
}

impl Case {
    /// Makes the folders and the store under a fresh canonical temp folder. Output: the case.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = disk::canonicalize(temp.path()).unwrap();
        let home_dir = root.join("home");
        let next = root.join("next");
        let stateroot = root.join("state");
        fill(&home_dir);
        disk::create_dir(&next).unwrap();
        disk::create_dir(&stateroot).unwrap();
        let mut state = Connection::open(stateroot.join("state.sqlite")).unwrap();
        home::initialize(&state).unwrap();
        let tx = state.transaction().unwrap();
        home::set_home(&tx, &home_dir).unwrap();
        tx.commit().unwrap();
        Self {
            _temp: temp,
            root,
            state,
            home: home_dir,
            next,
            stateroot,
            tickets: Tickets::new(),
        }
    }

    /// Records the pending move of both folders from the case's home into `target` for the
    /// row's exchange. Input: the target.
    fn record(&mut self, target: &Path) {
        let pending = PendingHome {
            request: "r1".to_owned(),
            exchange: EXCHANGE,
            origin: self.home.clone(),
            target: target.to_path_buf(),
            folders: FOLDERS.iter().map(|name| (*name).to_owned()).collect(),
        };
        let tx = self.state.transaction().unwrap();
        home::record_pending(&tx, &pending).unwrap();
        tx.commit().unwrap();
    }

    /// Asks the provider, with home moves served over `picks` and the case's state root,
    /// to move the home with the pick `id`. Inputs: the table and the id. Output: the answer.
    fn call(&self, picks: &Picks, id: u64) -> Result<fs::HomeMoved, Refusal> {
        let provider =
            FsCaps::new(&self.state, None, &self.tickets).with_home_move(picks, &self.stateroot);
        fs::Provide::move_home(&provider, CALLER, fs::Pick::from_kernel(id))
    }

    /// Whether every project folder is still whole in the case's home. Output: the answer.
    fn untouched(&self) -> bool {
        FOLDERS.iter().all(|name| {
            disk::read_to_string(self.home.join(name).join("marker"))
                .is_ok_and(|text| text == *name)
        })
    }

    /// The pending home move's exchange left in the store, if any. Output: it.
    fn pending_exchange(&self) -> Option<u64> {
        home::pending(&self.state)
            .unwrap()
            .map(|pending| pending.exchange)
    }

    /// The home the store saved, if any. Output: it.
    fn saved(&self) -> Option<PathBuf> {
        home::home(&self.state).unwrap()
    }
}

/// Makes `home` with each project folder holding a marker of its own name. Input: the home.
fn fill(home_dir: &Path) {
    for name in FOLDERS {
        disk::create_dir_all(home_dir.join(name)).unwrap();
        disk::write(home_dir.join(name).join("marker"), name).unwrap();
    }
}

/// Mints the projects plugin's pick of `target` for the row's exchange. Inputs: the table
/// and the target. Output: the held pick, which drops its pick when it goes.
fn mint<'p>(picks: &'p Picks, target: &Path) -> PickHeld<'p> {
    picks
        .mint(CALLER, PickKind::HomeTarget, EXCHANGE, target.to_path_buf())
        .unwrap()
}

/// The names in a folder, sorted. Input: the folder. Output: the names.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = disk::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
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

/// Asserts that an answer names none of the paths the row uses. Inputs: the answer and
/// the paths.
fn names_no_path(answer: &Result<fs::HomeMoved, Refusal>, paths: &[&Path]) {
    let shown = format!("{answer:?}");
    for path in paths {
        let text = path.to_str().unwrap();
        assert!(!shown.contains(text), "{shown} names {text}");
    }
}

/// Calls the home move with a pick of `target` and asserts the use-time scope refusal, no
/// path in it, the pending move cleared and the home untouched. Inputs: the case and the
/// target.
fn refused_at_use(case: &mut Case, target: &Path) {
    case.record(target);
    let picks = Picks::new();
    let held = mint(&picks, target);
    let moved = case.call(&picks, held.id());
    assert_eq!(
        moved,
        Err(rejected("fs_scope")),
        "a picked folder out of scope is refused at use"
    );
    names_no_path(&moved, &[target]);
    assert_eq!(
        case.pending_exchange(),
        None,
        "a refusal after the pick clears the pending move"
    );
    assert!(case.untouched(), "the home is untouched");
}

#[test]
fn the_planned_home_move_with_its_pick_moves_every_folder_and_records_the_new_home() {
    let mut case = Case::new();
    let next = case.next.clone();
    case.record(&next);
    let picks = Picks::new();
    let held = mint(&picks, &next);
    assert_eq!(
        case.call(&picks, held.id()),
        Ok(fs::HomeMoved { folders: 2 }),
        "every planned folder moves"
    );
    assert_eq!(names(&next), FOLDERS.to_vec());
    for name in FOLDERS {
        assert_eq!(
            disk::read_to_string(next.join(name).join("marker")).unwrap(),
            name
        );
    }
    assert!(names(&case.home).is_empty(), "the old home is empty");
    assert_eq!(case.saved(), Some(next));
    assert_eq!(case.pending_exchange(), None);
}

#[test]
fn a_pick_that_is_not_this_calls_own_is_refused_before_any_disk_work_and_leaves_the_pending_move() {
    for case_name in [
        "foreign",
        "used",
        "ended",
        "other exchange",
        "unknown",
        "other path",
    ] {
        let mut case = Case::new();
        let next = case.next.clone();
        let other = case.root.join("other");
        disk::create_dir(&other).unwrap();
        case.record(&next);
        let picks = Picks::new();
        let id = match case_name {
            "foreign" => {
                let held = picks
                    .mint("other", PickKind::HomeTarget, EXCHANGE, next.clone())
                    .unwrap();
                let id = held.id();
                std::mem::forget(held);
                id
            }
            "used" => {
                let held = mint(&picks, &next);
                let id = held.id();
                assert!(
                    picks
                        .take(CALLER, id, PickKind::HomeTarget, EXCHANGE)
                        .is_ok()
                );
                std::mem::forget(held);
                id
            }
            "ended" => mint(&picks, &next).id(),
            "other exchange" => {
                let held = picks
                    .mint(CALLER, PickKind::HomeTarget, EXCHANGE + 1, next.clone())
                    .unwrap();
                let id = held.id();
                std::mem::forget(held);
                id
            }
            "other path" => {
                let held = mint(&picks, &other);
                let id = held.id();
                std::mem::forget(held);
                id
            }
            _ => 99,
        };
        let moved = case.call(&picks, id);
        assert_eq!(moved, Err(rejected("fs_pick_refused")), "{case_name}");
        names_no_path(&moved, &[&next, &case.home, &other]);
        assert!(case.untouched(), "{case_name}: the home is untouched");
        assert!(names(&next).is_empty(), "{case_name}: nothing landed");
        assert!(
            names(&other).is_empty(),
            "{case_name}: nothing landed at the other path"
        );
        assert_eq!(
            case.pending_exchange(),
            Some(EXCHANGE),
            "{case_name}: the pending move stays"
        );
        let own = mint(&picks, &next);
        assert_eq!(
            case.call(&picks, own.id()),
            Ok(fs::HomeMoved { folders: 2 }),
            "{case_name}: the owner's own pick still moves the home"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_link_swapped_in_for_the_picked_folder_after_the_mint_is_refused_and_never_written_through() {
    let mut case = Case::new();
    let next = case.next.clone();
    case.record(&next);
    let picks = Picks::new();
    let held = mint(&picks, &next);
    let elsewhere = case.root.join("elsewhere");
    disk::create_dir(&elsewhere).unwrap();
    disk::rename(&next, case.root.join("away")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &next).unwrap();
    let moved = case.call(&picks, held.id());
    assert_eq!(
        moved,
        Err(rejected("fs_link")),
        "a link at the picked folder is refused"
    );
    names_no_path(&moved, &[&next, &elsewhere]);
    assert!(
        names(&elsewhere).is_empty(),
        "nothing went through the link"
    );
    assert!(case.untouched());
    assert_eq!(case.pending_exchange(), None);
}

#[test]
fn a_picked_folder_inside_the_state_root_is_refused_at_use() {
    let mut case = Case::new();
    let inside = case.stateroot.join("inner");
    disk::create_dir(&inside).unwrap();
    refused_at_use(&mut case, &inside);
    assert!(names(&inside).is_empty());
}

#[test]
fn a_picked_folder_that_is_the_home_is_refused_at_use() {
    let mut case = Case::new();
    let home_dir = case.home.clone();
    refused_at_use(&mut case, &home_dir);
}

#[test]
fn a_picked_folder_inside_the_home_is_refused_at_use() {
    let mut case = Case::new();
    let inside = case.home.join("inner");
    disk::create_dir(&inside).unwrap();
    refused_at_use(&mut case, &inside);
}

#[test]
fn a_picked_folder_holding_the_home_is_refused_at_use() {
    let mut case = Case::new();
    let root = case.root.clone();
    refused_at_use(&mut case, &root);
}

#[cfg(unix)]
#[test]
fn a_new_home_that_refuses_writes_is_refused_as_permission_denied_with_nothing_moved() {
    use std::os::unix::fs::PermissionsExt;
    let mut case = Case::new();
    let next = case.next.clone();
    case.record(&next);
    disk::set_permissions(&next, disk::Permissions::from_mode(0o555)).unwrap();
    let picks = Picks::new();
    let held = mint(&picks, &next);
    let moved = case.call(&picks, held.id());
    disk::set_permissions(&next, disk::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        moved,
        Err(failed("home_permission_denied")),
        "a new home that refuses writes is refused"
    );
    names_no_path(&moved, &[&next, &case.home]);
    assert!(case.untouched());
    assert!(names(&next).is_empty());
    assert_eq!(case.pending_exchange(), None);
}

#[cfg(target_os = "linux")]
#[test]
fn a_home_move_to_another_volume_copies_every_folder() {
    use std::os::unix::fs::MetadataExt;
    let mut case = Case::new();
    let volume = tempfile::tempdir_in("/dev/shm").unwrap();
    let next = disk::canonicalize(volume.path()).unwrap().join("next");
    disk::create_dir(&next).unwrap();
    assert_ne!(
        disk::metadata(&next).unwrap().dev(),
        disk::metadata(&case.home).unwrap().dev(),
        "the new home must sit on another volume than the old"
    );
    case.record(&next);
    let picks = Picks::new();
    let held = mint(&picks, &next);
    assert_eq!(
        case.call(&picks, held.id()),
        Ok(fs::HomeMoved { folders: 2 }),
        "every folder lands by copy"
    );
    assert_eq!(names(&next), FOLDERS.to_vec());
    for name in FOLDERS {
        assert_eq!(
            disk::read_to_string(next.join(name).join("marker")).unwrap(),
            name
        );
    }
    assert!(names(&case.home).is_empty(), "the old home is empty");
    assert_eq!(case.saved(), Some(next));
    assert_eq!(case.pending_exchange(), None);
}

#[cfg(windows)]
#[test]
#[ignore = "needs the hosted runner's second drive; hosted windows runs it"]
fn a_home_move_to_another_drive_copies_every_folder_on_windows() {
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "this row needs the hosted runner's second drive"
    );
    let runner_temp =
        std::env::var_os("RUNNER_TEMP").expect("RUNNER_TEMP is set on a hosted runner");
    let far = tempfile::tempdir_in(runner_temp).unwrap();
    let far_root = disk::canonicalize(far.path()).unwrap();
    let mut case = Case::new();
    assert_ne!(
        far_root.components().next(),
        case.root.components().next(),
        "the two temp folders sit on different drives"
    );
    let far_home = far_root.join("home");
    fill(&far_home);
    case.home = far_home.clone();
    let next = case.next.clone();
    case.record(&next);
    let picks = Picks::new();
    let held = mint(&picks, &next);
    assert_eq!(
        case.call(&picks, held.id()),
        Ok(fs::HomeMoved { folders: 2 }),
        "every folder lands on the other drive by copy"
    );
    assert_eq!(names(&next), FOLDERS.to_vec());
    for name in FOLDERS {
        assert_eq!(
            disk::read_to_string(next.join(name).join("marker")).unwrap(),
            name
        );
    }
    assert!(names(&far_home).is_empty(), "the old home is empty");
    assert_eq!(case.saved(), Some(next));
    assert_eq!(case.pending_exchange(), None);
}

#[test]
fn a_move_refused_on_its_second_folder_puts_the_first_back_and_forgets_the_pending_move() {
    let mut case = Case::new();
    let next = case.next.clone();
    disk::create_dir(next.join("beta")).unwrap();
    case.record(&next);
    let picks = Picks::new();
    let held = mint(&picks, &next);
    let moved = case.call(&picks, held.id());
    assert_eq!(
        moved,
        Err(failed("home_destination_exists")),
        "a taken name in the new home refuses the move"
    );
    assert!(case.untouched(), "the first folder is put back");
    assert_eq!(names(&next), ["beta"]);
    assert_eq!(case.saved(), Some(case.home.clone()));
    assert_eq!(case.pending_exchange(), None);
}

#[test]
fn a_call_with_no_pending_move_is_refused_before_any_disk_work() {
    let case = Case::new();
    let picks = Picks::new();
    let held = mint(&picks, &case.next);
    let moved = case.call(&picks, held.id());
    assert_eq!(
        moved,
        Err(rejected("home_move_not_pending")),
        "no pending home move is refused"
    );
    assert!(case.untouched());
    assert!(names(&case.next).is_empty());
}

#[test]
fn a_provider_without_a_home_move_refuses_every_home_move() {
    let mut case = Case::new();
    let next = case.next.clone();
    case.record(&next);
    let picks = Picks::new();
    let held = mint(&picks, &next);
    let provider = FsCaps::new(&case.state, None, &case.tickets);
    let moved = fs::Provide::move_home(&provider, CALLER, fs::Pick::from_kernel(held.id()));
    assert_eq!(
        moved,
        Err(rejected("fs_scope")),
        "a provider without a home move refuses it"
    );
    assert!(case.untouched());
    assert!(names(&next).is_empty());
    assert_eq!(case.pending_exchange(), Some(EXCHANGE));
}
