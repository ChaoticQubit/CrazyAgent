use super::super::held::hold;
use super::super::home::{self, PendingHome};
use super::{Ran, Settled, move_folders, settle};
use crate::StorageError;
use rusqlite::Connection;
use std::path::{Path, PathBuf};

use super::super::walk::{BEFORE_CHECK_ENTRY, BEFORE_PLACE, TestStep};
use super::{BETWEEN_SETTLE_TXS, FORCE_COPY, home_staging, sweep_target};

const FOLDERS: [&str; 2] = ["alpha", "beta"];

const EXCHANGE: u64 = 7;

/// A fixed 16 lowercase hex token, the shape a copy gives its staging and claim names.
const TOKEN: &str = "0123456789abcdef";

/// An old home holding two project folders with one marker file each, an empty new home
/// and a state root beside it, all in a fresh canonical temp folder.
struct Case {
    _temp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    next: PathBuf,
    state: PathBuf,
}

impl Case {
    /// Makes the folders under a fresh canonical temp folder. Output: the case.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let home = root.join("home");
        let next = root.join("next");
        let state = root.join("state");
        for name in FOLDERS {
            std::fs::create_dir_all(home.join(name)).unwrap();
            std::fs::write(home.join(name).join("marker"), name).unwrap();
        }
        std::fs::create_dir(&next).unwrap();
        std::fs::create_dir(&state).unwrap();
        Self {
            _temp: temp,
            root,
            home,
            next,
            state,
        }
    }

    fn folders() -> Vec<String> {
        FOLDERS.iter().map(|name| (*name).to_owned()).collect()
    }

    /// A store that saved the old home and recorded the pending move of both folders into
    /// `target` for the row's exchange. Input: the target. Output: the store.
    fn store(&self, target: &Path) -> Connection {
        let mut db = Connection::open_in_memory().unwrap();
        home::initialize(&db).unwrap();
        let tx = db.transaction().unwrap();
        home::set_home(&tx, &self.home).unwrap();
        home::record_pending(
            &tx,
            &PendingHome {
                request: "r1".to_owned(),
                exchange: EXCHANGE,
                origin: self.home.clone(),
                target: target.to_path_buf(),
                folders: Self::folders(),
            },
        )
        .unwrap();
        tx.commit().unwrap();
        db
    }

    /// Moves the named folders from the old home into `target` by plain renames, as a move
    /// that landed them before its settle. Inputs: the names and the target.
    fn landed(&self, names: &[&str], target: &Path) {
        for name in names {
            std::fs::rename(self.home.join(name), target.join(name)).unwrap();
        }
    }

    /// Whether every project folder is still whole in the old home. Output: the answer.
    fn untouched(&self) -> bool {
        FOLDERS.iter().all(|name| {
            std::fs::read_to_string(self.home.join(name).join("marker"))
                .is_ok_and(|text| text == *name)
        })
    }
}

/// How a settle went, as a row reads it: None when it gave no settle (an error or no
/// pending move for it), else the refusal code, None when the new home was recorded.
/// Input: the settle's result. Output: the answer.
fn code(settled: &Result<Option<Settled>, StorageError>) -> Option<Option<String>> {
    settled
        .as_ref()
        .ok()
        .and_then(Option::as_ref)
        .map(|settled| settled.refused.as_ref().map(|refused| refused.0.clone()))
}

/// The pending move's exchange left in the store, if any. Input: the store. Output: it.
fn pending_exchange(db: &Connection) -> Option<u64> {
    home::pending(db).unwrap().map(|pending| pending.exchange)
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

/// Runs `body` with every folder of a move copied, never renamed, on this thread, clearing
/// that after, also on a panic. Input: the body. Output: its result.
fn with_copy<T>(body: impl FnOnce() -> T) -> T {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            FORCE_COPY.with(|cell| cell.set(false));
        }
    }
    FORCE_COPY.with(|cell| cell.set(true));
    let _clear = Clear;
    body()
}

/// Sets the step a test runs at a walk spot on this thread. Inputs: the spot and the step.
fn set_step(spot: &'static std::thread::LocalKey<TestStep>, run: impl FnOnce() + 'static) {
    spot.with(|step| *step.borrow_mut() = Some(Box::new(run)));
}

/// Stops the running call as a crash would, unwinding without the panic hook's report.
fn crash() {
    std::panic::resume_unwind(Box::new("stopped by the row"));
}

/// The one staging folder of the row's exchange in a folder. Input: the folder. Output:
/// its path.
fn staging_in(folder: &Path) -> PathBuf {
    let prefix = home_staging(EXCHANGE);
    let found: Vec<String> = names(folder)
        .into_iter()
        .filter(|name| name.starts_with(&prefix))
        .collect();
    assert_eq!(found.len(), 1, "one staging folder of the exchange");
    folder.join(&found[0])
}

/// Makes `at` a link to the folder `target`: a symlink on Unix, a junction on Windows.
/// Inputs: the target and the link's path.
fn link_folder(target: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, at).unwrap();
    #[cfg(windows)]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(at)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "the junction is made: {made:?}");
    }
}

/// Moves the case's folders into its new home after that home was renamed away and an
/// empty folder put at its path, copied when asked. Inputs: the case and whether to copy.
/// Output: the move's code.
fn move_after_rename(case: &Case, copy: bool) -> Result<(), String> {
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    std::fs::rename(&case.next, case.root.join("held")).unwrap();
    std::fs::create_dir(&case.next).unwrap();
    let run = || move_folders(&from, &to, &Case::folders(), EXCHANGE).map_err(|error| error.0);
    if copy { with_copy(run) } else { run() }
}

/// Holds both homes, swaps the new home for a fresh folder holding `sentinel/keep`, puts a
/// `beta` in the held folder and runs the copy. Inputs: the case and the sentinel's name.
/// Output: the held folder's path and the move's result.
fn copy_into_swapped(case: &Case, sentinel: &str) -> (PathBuf, Result<(), String>) {
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let held = case.root.join("held");
    std::fs::rename(&case.next, &held).unwrap();
    std::fs::create_dir_all(case.next.join(sentinel)).unwrap();
    std::fs::write(case.next.join(sentinel).join("keep"), "keep").unwrap();
    std::fs::create_dir(held.join("beta")).unwrap();
    let moved = with_copy(|| move_folders(&from, &to, &Case::folders(), EXCHANGE));
    (held, moved.map_err(|failure| failure.0))
}

#[test]
fn a_new_home_renamed_after_it_was_held_is_refused_and_every_folder_returns() {
    let case = Case::new();
    assert_eq!(
        move_after_rename(&case, false),
        Err("fs_scope".to_owned()),
        "a new home renamed after it was held is refused"
    );
    assert!(case.untouched(), "every folder is back in the old home");
    assert!(names(&case.root.join("held")).is_empty());
    assert!(names(&case.next).is_empty());
}

#[test]
fn a_new_home_renamed_after_it_was_held_is_refused_and_every_copied_folder_returns() {
    let case = Case::new();
    assert_eq!(
        move_after_rename(&case, true),
        Err("fs_scope".to_owned()),
        "a new home renamed after it was held is refused after a copy"
    );
    assert!(case.untouched(), "every folder is back in the old home");
    assert!(names(&case.root.join("held")).is_empty());
    assert!(names(&case.next).is_empty());
}

#[test]
fn a_copy_refused_in_the_held_new_home_rolls_back_without_touching_the_swapped_in_folder() {
    let case = Case::new();
    let (held, moved) = copy_into_swapped(&case, "gamma");
    assert_eq!(
        moved,
        Err("home_destination_exists".to_owned()),
        "a copy onto a taken name in the held new home is refused"
    );
    assert!(case.untouched(), "the old home is whole again");
    assert_eq!(names(&held), vec!["beta".to_owned()]);
    assert_eq!(names(&case.next), vec!["gamma".to_owned()]);
    assert_eq!(
        std::fs::read_to_string(case.next.join("gamma").join("keep")).unwrap(),
        "keep"
    );
}

#[test]
fn a_rollback_never_removes_a_folder_of_the_same_name_in_the_swapped_in_folder() {
    let case = Case::new();
    let (held, moved) = copy_into_swapped(&case, "beta");
    assert_eq!(
        moved,
        Err("home_destination_exists".to_owned()),
        "a copy onto a taken name in the held new home is refused"
    );
    assert!(case.untouched(), "the old home is whole again");
    assert_eq!(names(&held), vec!["beta".to_owned()]);
    assert_eq!(names(&case.next), vec!["beta".to_owned()]);
    assert_eq!(
        std::fs::read_to_string(case.next.join("beta").join("keep")).unwrap(),
        "keep"
    );
}

#[test]
fn a_copy_whose_check_fails_leaves_the_old_home_whole_and_no_staging() {
    use std::io::Write;
    let case = Case::new();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let next = case.next.clone();
    set_step(&BEFORE_CHECK_ENTRY, move || {
        let marker = staging_in(&next).join("marker");
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(marker)
            .unwrap();
        file.write_all(b"x").unwrap();
    });
    let moved = with_copy(|| move_folders(&from, &to, &Case::folders(), EXCHANGE));
    assert_eq!(
        moved.map_err(|error| error.0),
        Err("home_copy_unverified".to_owned()),
        "a copy whose check fails is refused"
    );
    assert!(case.untouched(), "the old home is whole");
    assert!(
        names(&case.next).is_empty(),
        "no folder and no staging shows"
    );
}

#[test]
fn a_copy_lands_every_folder_and_clears_the_old_home_only_after_its_check() {
    let case = Case::new();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let moved = with_copy(|| move_folders(&from, &to, &Case::folders(), EXCHANGE));
    assert_eq!(
        moved.map_err(|error| error.0),
        Ok(()),
        "every folder lands by copy"
    );
    assert_eq!(names(&case.next), FOLDERS.to_vec());
    for name in FOLDERS {
        assert_eq!(
            std::fs::read_to_string(case.next.join(name).join("marker")).unwrap(),
            name
        );
    }
    assert!(names(&case.home).is_empty());
}

#[test]
fn a_copy_stopped_before_its_place_leaves_the_old_home_whole_and_the_sweep_takes_only_staging() {
    let case = Case::new();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    set_step(&BEFORE_PLACE, crash);
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_copy(|| move_folders(&from, &to, &Case::folders(), EXCHANGE))
    }));
    assert!(stopped.is_err(), "the stop unwinds before its place");
    assert!(case.untouched(), "nothing was taken from the old home");
    let staging: Vec<String> = names(&case.next)
        .into_iter()
        .filter(|name| name.starts_with(&home_staging(EXCHANGE)))
        .collect();
    assert_eq!(staging.len(), 1, "the stop left its staging folder");
    let elsewhere = case.root.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("kept"), "kept").unwrap();
    let link = format!("{}fedcba9876543210", home_staging(EXCHANGE));
    link_folder(&elsewhere, &case.next.join(&link));
    std::fs::create_dir(case.next.join("owner-folder")).unwrap();
    assert_eq!(
        sweep_target(&to, EXCHANGE + 1),
        0,
        "another move's sweep takes nothing"
    );
    assert_eq!(sweep_target(&to, EXCHANGE), 1);
    assert_eq!(
        names(&case.next),
        vec![link, "owner-folder".to_owned()],
        "only the staging folder went; the link and the owner's folder stay"
    );
    assert_eq!(
        std::fs::read_to_string(elsewhere.join("kept")).unwrap(),
        "kept",
        "nothing was removed through the link"
    );
}

#[test]
fn a_new_home_renamed_between_move_and_settle_is_not_recorded_and_refuses_fs_scope() {
    let case = Case::new();
    let db = case.store(&case.next);
    case.landed(&FOLDERS, &case.next);
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let held = case.root.join("held");
    std::fs::rename(&case.next, &held).unwrap();
    link_folder(&held, &case.next);
    let settled = settle(
        &db,
        &case.state,
        Some(EXCHANGE),
        Ran::Through,
        Some((&from, &to)),
    );
    assert_eq!(
        code(&settled),
        Some(Some("fs_scope".to_owned())),
        "a new home renamed after the move is refused fs_scope"
    );
    assert_eq!(home::home(&db).unwrap(), Some(case.home.clone()));
    assert_eq!(pending_exchange(&db), Some(EXCHANGE));
    let settled = settled.unwrap().unwrap();
    assert_eq!(
        settled.arrived,
        Case::folders(),
        "what landed is still reported"
    );
}

#[test]
fn a_user_folder_named_like_staging_in_the_saved_home_survives_a_start_sweep() {
    let case = Case::new();
    let db = case.store(&case.next);
    case.landed(&FOLDERS, &case.next);
    let ours = format!("{}{TOKEN}", home_staging(EXCHANGE));
    let other = format!("{}{TOKEN}", home_staging(EXCHANGE + 1));
    let user = ".crazyagent-adding-x".to_owned();
    let claim = format!(".crazyagent-claim-{TOKEN}");
    for folder in [
        case.next.join(&ours),
        case.home.join(&ours),
        case.next.join(&other),
        case.next.join(&user),
        case.next.join(&claim),
    ] {
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("inside"), "inside").unwrap();
    }
    let settled = settle(&db, &case.state, None, Ran::Through, None);
    assert!(
        settled.as_ref().is_ok_and(Option::is_some),
        "the start settle finishes the pending move"
    );
    let mut kept = vec![other, user, claim, "alpha".to_owned(), "beta".to_owned()];
    kept.sort();
    assert_eq!(
        names(&case.next),
        kept,
        "only the pending move's staging left the new home"
    );
    assert!(
        names(&case.home).is_empty(),
        "the pending move's staging left the old home"
    );
    assert_eq!(home::home(&db).unwrap(), Some(case.next.clone()));
    assert_eq!(pending_exchange(&db), None);
}

#[test]
fn a_settle_stopped_after_its_record_cleans_up_on_the_next_start() {
    let case = Case::new();
    let db = case.store(&case.next);
    case.landed(&["beta"], &case.next);
    let staging = case.next.join(format!("{}{TOKEN}", home_staging(EXCHANGE)));
    std::fs::create_dir(&staging).unwrap();
    let claim = case
        .home
        .join("alpha")
        .join(format!(".crazyagent-claim-{TOKEN}"));
    std::fs::create_dir(&claim).unwrap();
    std::fs::write(claim.join("kept.txt"), "kept").unwrap();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    BETWEEN_SETTLE_TXS.with(|step| *step.borrow_mut() = Some(Box::new(crash)));
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        settle(
            &db,
            &case.state,
            Some(EXCHANGE),
            Ran::Through,
            Some((&from, &to)),
        )
    }));
    assert!(
        stopped.is_err(),
        "the settle stops between its transactions"
    );
    assert_eq!(
        pending_exchange(&db),
        Some(EXCHANGE),
        "the pending row stays"
    );
    assert!(staging.is_dir(), "the staging stays until the cleanup");
    assert!(claim.is_dir(), "the claim folder stays until the cleanup");
    let settled = settle(&db, &case.state, None, Ran::Through, None);
    assert_eq!(
        code(&settled),
        Some(Some("home_move_partial".to_owned())),
        "the next start settles the same move again"
    );
    assert!(!staging.exists(), "the staging is swept");
    assert_eq!(
        std::fs::read_to_string(case.home.join("alpha").join("kept.txt")).unwrap(),
        "kept",
        "the claimed entry is back"
    );
    assert!(!claim.exists(), "the claim folder is gone");
    assert_eq!(pending_exchange(&db), Some(EXCHANGE));
    assert_eq!(home::home(&db).unwrap(), Some(case.home.clone()));
}

#[cfg(windows)]
#[test]
#[ignore = "needs the hosted runner's second drive; hosted windows runs it"]
fn a_move_to_another_drive_copies_every_folder_and_leaves_no_staging() {
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "this row needs the hosted runner's second drive"
    );
    let runner_temp =
        std::env::var_os("RUNNER_TEMP").expect("RUNNER_TEMP is set on a hosted runner");
    let far = tempfile::tempdir_in(runner_temp).unwrap();
    let far_root = std::fs::canonicalize(far.path()).unwrap();
    let case = Case::new();
    assert_ne!(
        far_root.components().next(),
        case.root.components().next(),
        "the two temp folders sit on different drives"
    );
    let next = far_root.join("next");
    std::fs::create_dir(&next).unwrap();
    let from = hold(&case.home).unwrap();
    let to = hold(&next).unwrap();
    let moved = move_folders(&from, &to, &Case::folders(), EXCHANGE);
    assert_eq!(
        moved.map_err(|error| error.0),
        Ok(()),
        "every folder lands on the other drive by copy"
    );
    assert_eq!(
        names(&next),
        FOLDERS.to_vec(),
        "every folder and no staging is in the new home"
    );
    for name in FOLDERS {
        assert_eq!(
            std::fs::read_to_string(next.join(name).join("marker")).unwrap(),
            name
        );
    }
    assert!(names(&case.home).is_empty(), "the old home is empty");
}

/// A folder's or file's access list, read through a handle closed on return, each entry's
/// inherited mark cleared. Input: the path. Output: the list.
#[cfg(windows)]
fn access_list(path: &Path) -> Vec<u8> {
    use super::super::move_dir::platform::{FILE_READ_ATTRIBUTES, READ_CONTROL, opened};
    use crazyagent_win_sandbox::private;
    let entry = opened(path, READ_CONTROL | FILE_READ_ATTRIBUTES, "row").unwrap();
    let list = private::facts(&entry).unwrap().list;
    private::uninherited(&list.expect("the entry has an access list")).unwrap()
}

#[cfg(windows)]
#[test]
#[ignore = "needs the hosted runner's second drive; hosted windows runs it"]
fn a_move_to_another_drive_keeps_the_source_folders_access_list() {
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "this row needs the hosted runner's second drive"
    );
    let runner_temp =
        std::env::var_os("RUNNER_TEMP").expect("RUNNER_TEMP is set on a hosted runner");
    let far = tempfile::tempdir_in(runner_temp).unwrap();
    let far_root = std::fs::canonicalize(far.path()).unwrap();
    let case = Case::new();
    assert_ne!(
        far_root.components().next(),
        case.root.components().next(),
        "the two temp folders sit on different drives"
    );
    let plain = far.path().join("next");
    std::fs::create_dir(&plain).unwrap();
    let granted = std::process::Command::new("icacls")
        .arg(&plain)
        .args(["/grant", "*S-1-5-11:(OI)(CI)M"])
        .output()
        .unwrap();
    assert!(granted.status.success(), "the grant is made: {granted:?}");
    let shown = std::process::Command::new("icacls")
        .arg(&plain)
        .output()
        .unwrap();
    let listed = String::from_utf8_lossy(&shown.stdout);
    assert!(
        listed.contains("Authenticated Users:(OI)(CI)(M)"),
        "the new home hands Authenticated Users modify on what is made in it: {listed}"
    );
    let next = far_root.join("next");
    let lists = |home: &Path| {
        FOLDERS.map(|name| {
            let folder = home.join(name);
            (access_list(&folder), access_list(&folder.join("marker")))
        })
    };
    let before = lists(&case.home);
    let from = hold(&case.home).unwrap();
    let to = hold(&next).unwrap();
    let moved = move_folders(&from, &to, &Case::folders(), EXCHANGE);
    assert_eq!(
        moved.map_err(|error| error.0),
        Ok(()),
        "every folder lands in a new home other users can open"
    );
    let after = lists(&next);
    assert_eq!(
        after, before,
        "each copied folder and the file in it keep the access list they had"
    );
    let user = crazyagent_win_sandbox::private::user_sid().unwrap();
    for (folder, _) in &after {
        assert_eq!(
            crazyagent_win_sandbox::dacl::inherited_grantee(folder, &user),
            Ok(None),
            "a copied folder hands no other account access to what is made in it"
        );
    }
}

#[test]
fn a_renamed_move_lands_every_folder_and_the_settle_records_the_new_home() {
    let case = Case::new();
    let db = case.store(&case.next);
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let moved = move_folders(&from, &to, &Case::folders(), EXCHANGE);
    assert_eq!(
        moved.map_err(|error| error.0),
        Ok(()),
        "every folder lands by rename"
    );
    let settled = settle(
        &db,
        &case.state,
        Some(EXCHANGE),
        Ran::Through,
        Some((&from, &to)),
    );
    assert_eq!(
        code(&settled),
        Some(None),
        "the settle records the new home"
    );
    assert_eq!(home::home(&db).unwrap(), Some(case.next.clone()));
    assert_eq!(pending_exchange(&db), None);
    for name in FOLDERS {
        assert_eq!(
            std::fs::read_to_string(case.next.join(name).join("marker")).unwrap(),
            name
        );
    }
}

#[test]
fn a_settle_for_another_exchange_leaves_the_pending_move() {
    let case = Case::new();
    let db = case.store(&case.next);
    let settled = settle(&db, &case.state, Some(EXCHANGE + 1), Ran::Through, None);
    assert!(
        matches!(settled, Ok(None)),
        "another exchange's settle does nothing"
    );
    assert_eq!(pending_exchange(&db), Some(EXCHANGE));
    assert_eq!(home::home(&db).unwrap(), Some(case.home.clone()));
}

#[test]
fn a_settle_whose_move_never_ran_forgets_the_pending_and_records_nothing() {
    let case = Case::new();
    let db = case.store(&case.next);
    let settled = settle(&db, &case.state, Some(EXCHANGE), Ran::Not, None);
    assert!(
        matches!(settled, Ok(None)),
        "a move that never ran is forgotten"
    );
    assert_eq!(pending_exchange(&db), None);
    assert_eq!(home::home(&db).unwrap(), Some(case.home.clone()));
    assert!(case.untouched(), "no folder moved");
}

#[test]
fn a_settle_with_one_folder_not_arrived_keeps_the_record_and_reports_partial() {
    let case = Case::new();
    let db = case.store(&case.next);
    case.landed(&["alpha"], &case.next);
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let settled = settle(
        &db,
        &case.state,
        Some(EXCHANGE),
        Ran::Through,
        Some((&from, &to)),
    );
    assert_eq!(
        code(&settled),
        Some(Some("home_move_partial".to_owned())),
        "a folder short refuses as partial"
    );
    assert_eq!(home::home(&db).unwrap(), Some(case.home.clone()));
    assert_eq!(pending_exchange(&db), Some(EXCHANGE));
    let settled = settled.unwrap().unwrap();
    assert_eq!(settled.arrived, vec!["alpha".to_owned()]);
}

#[test]
fn a_start_settle_with_the_old_home_gone_records_the_new_home() {
    let case = Case::new();
    let db = case.store(&case.next);
    case.landed(&FOLDERS, &case.next);
    std::fs::remove_dir_all(&case.home).unwrap();
    let settled = settle(&db, &case.state, None, Ran::Through, None);
    assert_eq!(
        code(&settled),
        Some(None),
        "the new home is recorded with the old one gone"
    );
    assert_eq!(home::home(&db).unwrap(), Some(case.next.clone()));
    assert_eq!(pending_exchange(&db), None);
}

#[test]
fn a_start_settle_with_the_new_home_inside_the_state_root_keeps_the_record_and_refuses_fs_scope() {
    let case = Case::new();
    let inside = case.state.join("next");
    std::fs::create_dir(&inside).unwrap();
    let db = case.store(&inside);
    case.landed(&FOLDERS, &inside);
    let settled = settle(&db, &case.state, None, Ran::Through, None);
    assert_eq!(
        code(&settled),
        Some(Some("fs_scope".to_owned())),
        "a new home inside the state root is refused"
    );
    assert_eq!(home::home(&db).unwrap(), Some(case.home.clone()));
    assert_eq!(pending_exchange(&db), Some(EXCHANGE));
}

#[test]
#[should_panic(expected = "a home move settles outside any open transaction")]
fn a_settle_inside_an_open_transaction_panics() {
    let case = Case::new();
    let db = case.store(&case.next);
    db.execute_batch("BEGIN").unwrap();
    let _settled = settle(&db, &case.state, None, Ran::Through, None);
}

#[test]
fn a_folder_named_out_of_the_old_home_is_refused_before_any_disk_work() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let home = root.join("a").join("home");
    let next = root.join("b").join("next");
    let sibling = root.join("a").join("x");
    for folder in [&home, &next, &sibling] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(sibling.join("marker"), "x").unwrap();
    let from = hold(&home).unwrap();
    let to = hold(&next).unwrap();
    let moved = move_folders(&from, &to, &["../x".to_owned()], EXCHANGE);
    assert_eq!(
        moved.map_err(|error| error.0),
        Err("home_folder_name_invalid".to_owned()),
        "a folder named out of the old home is refused"
    );
    assert_eq!(
        std::fs::read_to_string(sibling.join("marker")).unwrap(),
        "x",
        "the old home's sibling stays"
    );
    assert!(
        std::fs::symlink_metadata(root.join("b").join("x")).is_err(),
        "nothing lands beside the new home"
    );
}

#[test]
fn a_stale_pending_name_out_of_the_home_never_touches_a_claim_folder_beside_it() {
    let case = Case::new();
    let db = case.store(&case.next);
    let changed = db
        .execute(
            "UPDATE fs_home_pending SET folders = ?1 WHERE singleton = 1",
            ["[\"../x\"]"],
        )
        .unwrap();
    assert_eq!(changed, 1, "the stale row is written");
    let claim = case
        .root
        .join("x")
        .join(format!(".crazyagent-claim-{TOKEN}"));
    std::fs::create_dir_all(&claim).unwrap();
    std::fs::write(claim.join("kept.txt"), "kept").unwrap();
    let settled = settle(&db, &case.state, None, Ran::Through, None);
    assert_eq!(
        code(&settled),
        Some(Some("home_move_partial".to_owned())),
        "a name out of the home never arrives"
    );
    assert_eq!(pending_exchange(&db), None, "the pending row is cleared");
    assert_eq!(home::home(&db).unwrap(), Some(case.home.clone()));
    assert!(case.untouched(), "the old home stays whole");
    assert!(
        std::fs::read_to_string(claim.join("kept.txt")).is_ok_and(|text| text == "kept"),
        "a claim folder beside the home is left untouched"
    );
    assert!(
        !case.root.join("x").join("kept.txt").exists(),
        "nothing is put back beside the home"
    );
}

#[test]
fn a_stale_pending_name_holding_a_separator_never_counts_as_arrived() {
    let case = Case::new();
    let db = case.store(&case.next);
    let changed = db
        .execute(
            "UPDATE fs_home_pending SET folders = ?1 WHERE singleton = 1",
            ["[\"sub/x\"]"],
        )
        .unwrap();
    assert_eq!(changed, 1, "the stale row is written");
    std::fs::create_dir_all(case.next.join("sub").join("x")).unwrap();
    let settled = settle(&db, &case.state, None, Ran::Through, None);
    assert_eq!(
        code(&settled),
        Some(Some("home_move_partial".to_owned())),
        "a name holding a separator never arrives"
    );
    assert_eq!(pending_exchange(&db), None, "the pending row is cleared");
    assert_eq!(
        home::home(&db).unwrap(),
        Some(case.home.clone()),
        "nothing moved, so the old home stays recorded"
    );
}
