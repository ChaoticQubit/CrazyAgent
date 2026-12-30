use super::super::held::hold;
use super::super::home::{self, PendingHome};
use super::super::walk::{
    AFTER_CLAIM_ENTRY, BEFORE_CLEAR_SOURCE, BEFORE_PLACE, BEFORE_REMOVE_ENTRY, TestStep,
};
#[cfg(unix)]
use super::BEFORE_PUT_BACK;
use super::{
    BETWEEN_SETTLE_TXS, FORCE_COPY, Ran, Way, finish_or_undo, move_folders, move_one, recover,
    settle, unfinished,
};
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::thread::LocalKey;

const EXCHANGE: u64 = 9;

const FILES: [(&str, &str); 4] = [
    ("alpha/one", "first"),
    ("alpha/deep/two", "second"),
    ("beta/one", "third"),
    ("beta/deep/two", "fourth"),
];

/// Two project folders in an old home, an empty new home, a state root and a store holding
/// the pending move of both.
struct Case {
    _temp: tempfile::TempDir,
    home: PathBuf,
    next: PathBuf,
    state: PathBuf,
    db: Connection,
}

impl Case {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (home, next, state) = (root.join("home"), root.join("next"), root.join("state"));
        for (path, text) in FILES {
            std::fs::create_dir_all(home.join(path).parent().unwrap()).unwrap();
            std::fs::write(home.join(path), text).unwrap();
        }
        std::fs::create_dir(&next).unwrap();
        std::fs::create_dir(&state).unwrap();
        let mut db = Connection::open_in_memory().unwrap();
        home::initialize(&db).unwrap();
        let tx = db.transaction().unwrap();
        home::set_home(&tx, &home).unwrap();
        home::record_pending(
            &tx,
            &PendingHome {
                request: "r1".to_owned(),
                exchange: EXCHANGE,
                origin: home.clone(),
                target: next.clone(),
                folders: vec!["alpha".to_owned(), "beta".to_owned()],
            },
        )
        .unwrap();
        tx.commit().unwrap();
        Self {
            _temp: temp,
            home,
            next,
            state,
            db,
        }
    }

    fn landed(&self, name: &str) {
        std::fs::rename(self.home.join(name), self.next.join(name)).unwrap();
    }

    /// Moves one folder by checked copy and stops it at a spot, as a crash would.
    fn copy_stopped(&self, name: &str, spot: &'static LocalKey<TestStep>) {
        let from = hold(&self.home).unwrap();
        let to = hold(&self.next).unwrap();
        crashed(spot, || {
            let _ = move_folders(&from, &to, &[name.to_owned()], EXCHANGE);
        });
    }

    /// Recovers twice and checks that the move is over: the saved home holds every file with
    /// its bytes, the other home holds nothing, and no record is left.
    fn converges(&self, at_new_home: bool) {
        recover(&self.db, &self.state).unwrap();
        recover(&self.db, &self.state).unwrap();
        let (kept, emptied) = if at_new_home {
            (&self.next, &self.home)
        } else {
            (&self.home, &self.next)
        };
        assert_eq!(home::home(&self.db).unwrap().as_ref(), Some(kept));
        assert!(home::pending(&self.db).unwrap().is_none());
        let want: BTreeMap<String, String> = FILES
            .iter()
            .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
            .collect();
        assert_eq!(files(kept), want);
        assert_eq!(
            std::fs::read_dir(emptied).unwrap().count(),
            0,
            "{emptied:?}"
        );
    }
}

/// Every file under a folder by its path below it, leftovers of a copy or a claim included.
fn files(root: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let below = path.strip_prefix(root).unwrap();
            let name: Vec<_> = below.iter().map(|part| part.to_string_lossy()).collect();
            found.insert(name.join("/"), std::fs::read_to_string(&path).unwrap());
        }
    }
    found
}

fn crash() {
    std::panic::resume_unwind(Box::new("stopped by the row"));
}

/// Runs a body with every move copied and a crash set at one spot, and checks it stopped.
fn crashed(spot: &'static LocalKey<TestStep>, body: impl FnOnce()) {
    FORCE_COPY.with(|cell| cell.set(true));
    spot.with(|step| *step.borrow_mut() = Some(Box::new(crash)));
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(body));
    FORCE_COPY.with(|cell| cell.set(false));
    assert!(stopped.is_err(), "the move stops at the spot");
}

#[test]
fn a_planned_move_of_an_empty_home_is_forgotten() {
    let mut case = Case::new();
    for name in ["alpha", "beta"] {
        std::fs::remove_dir_all(case.home.join(name)).unwrap();
    }
    let tx = case.db.transaction().unwrap();
    home::clear_pending(&tx, EXCHANGE).unwrap();
    home::record_pending(
        &tx,
        &PendingHome {
            request: "r2".to_owned(),
            exchange: EXCHANGE,
            origin: case.home.clone(),
            target: case.next.clone(),
            folders: Vec::new(),
        },
    )
    .unwrap();
    tx.commit().unwrap();
    recover(&case.db, &case.state).unwrap();
    assert_eq!(home::home(&case.db).unwrap().as_ref(), Some(&case.home));
    assert!(home::pending(&case.db).unwrap().is_none());
}

#[test]
fn a_move_stopped_before_any_folder_is_forgotten() {
    Case::new().converges(false);
}

#[test]
fn a_move_stopped_after_some_folders_is_undone() {
    let case = Case::new();
    case.landed("beta");
    case.converges(false);
}

#[test]
fn a_move_whose_folders_all_arrived_ends_at_the_new_home() {
    let case = Case::new();
    case.landed("alpha");
    case.landed("beta");
    case.converges(true);
}

#[test]
fn a_move_stopped_between_the_settle_transactions_ends_at_the_new_home() {
    let case = Case::new();
    case.landed("alpha");
    case.landed("beta");
    BETWEEN_SETTLE_TXS.with(|step| *step.borrow_mut() = Some(Box::new(crash)));
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        settle(&case.db, &case.state, Some(EXCHANGE), Ran::Through, None)
    }));
    assert!(stopped.is_err());
    case.converges(true);
}

#[test]
fn a_copy_stopped_at_any_spot_of_a_folder_loses_no_file() {
    for spot in [
        &BEFORE_PLACE,
        &BEFORE_CLEAR_SOURCE,
        &AFTER_CLAIM_ENTRY,
        &BEFORE_REMOVE_ENTRY,
    ] {
        let first = Case::new();
        first.copy_stopped("alpha", spot);
        first.converges(false);
        let last = Case::new();
        last.landed("alpha");
        last.copy_stopped("beta", spot);
        last.converges(!std::ptr::eq(spot, &BEFORE_PLACE));
    }
}

#[test]
fn a_put_back_stopped_while_it_cleared_the_new_home_loses_no_file() {
    for spot in [&BEFORE_CLEAR_SOURCE, &AFTER_CLAIM_ENTRY] {
        let case = Case::new();
        case.landed("alpha");
        let from = hold(&case.home).unwrap();
        let to = hold(&case.next).unwrap();
        crashed(spot, || {
            let _ = move_one(&to, &from, "alpha", &super::home_staging(EXCHANGE));
        });
        case.converges(false);
    }
}

#[test]
fn a_recovery_stopped_itself_finishes_on_the_next_start() {
    for spot in [&AFTER_CLAIM_ENTRY, &BEFORE_REMOVE_ENTRY] {
        let case = Case::new();
        case.copy_stopped("alpha", &BEFORE_CLEAR_SOURCE);
        crashed(spot, || {
            let _ = recover(&case.db, &case.state);
        });
        case.converges(false);
    }
}

#[test]
fn a_file_added_to_a_half_cleared_folder_is_kept_with_the_rest() {
    let case = Case::new();
    case.copy_stopped("alpha", &AFTER_CLAIM_ENTRY);
    std::fs::write(case.home.join("alpha").join("added"), "new").unwrap();
    recover(&case.db, &case.state).unwrap();
    let found = files(&case.home);
    assert_eq!(found.len(), FILES.len() + 1, "{found:?}");
    assert_eq!(found["alpha/added"], "new");
    assert!(files(&case.next).is_empty());
}

#[test]
fn a_home_that_cannot_be_reached_keeps_the_record_for_a_later_start() {
    let case = Case::new();
    case.landed("alpha");
    let away = case.next.with_file_name("away");
    std::fs::rename(&case.next, &away).unwrap();
    assert!(recover(&case.db, &case.state).is_err());
    assert!(home::pending(&case.db).unwrap().is_some());
    std::fs::rename(&away, &case.next).unwrap();
    case.converges(false);
}

/// Both homes' files by their path below a home; a path in both must hold the same bytes.
#[cfg(unix)]
fn across(case: &Case) -> BTreeMap<String, String> {
    let mut all = files(&case.home);
    for (path, text) in files(&case.next) {
        assert_eq!(*all.entry(path).or_insert_with(|| text.clone()), text);
    }
    all
}

fn every_file() -> BTreeMap<String, String> {
    FILES
        .iter()
        .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
        .collect()
}

#[cfg(unix)]
fn mode(folder: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Runs the whole move so that beta fails on a folder already in the new home and alpha
/// cannot be put back, then settles it as a live move does.
#[cfg(unix)]
fn split(case: &Case, copy: bool) {
    std::fs::create_dir(case.next.join("beta")).unwrap();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let home = case.home.clone();
    BEFORE_PUT_BACK.with(|step| *step.borrow_mut() = Some(Box::new(move || mode(&home, 0o555))));
    FORCE_COPY.with(|cell| cell.set(copy));
    let moved = move_folders(
        &from,
        &to,
        &["alpha".to_owned(), "beta".to_owned()],
        EXCHANGE,
    );
    FORCE_COPY.with(|cell| cell.set(false));
    mode(&case.home, 0o755);
    assert_eq!(moved.unwrap_err().0, "home_move_partial");
    let settled = settle(
        &case.db,
        &case.state,
        Some(EXCHANGE),
        Ran::Through,
        Some((&from, &to)),
    );
    assert!(settled.unwrap().unwrap().refused.is_some());
    assert!(home::pending(&case.db).unwrap().is_some());
    assert!(unfinished(&case.db).unwrap());
    assert_eq!(home::home(&case.db).unwrap().as_ref(), Some(&case.home));
    assert_eq!(across(case), every_file());
    assert!(case.next.join("alpha/one").is_file());
}

/// Checks that the owner's choice ended the move with every file in the saved home.
fn ended(case: &Case, way: Way) {
    finish_or_undo(&case.db, &case.state, way).unwrap();
    finish_or_undo(&case.db, &case.state, way).unwrap();
    let (kept, emptied) = match way {
        Way::Finish => (&case.next, &case.home),
        Way::Undo => (&case.home, &case.next),
    };
    assert!(home::pending(&case.db).unwrap().is_none());
    assert!(!unfinished(&case.db).unwrap());
    assert_eq!(home::home(&case.db).unwrap().as_ref(), Some(kept));
    assert_eq!(files(kept), every_file());
    assert!(files(emptied).is_empty(), "{emptied:?}");
}

#[cfg(unix)]
#[test]
fn a_move_that_could_not_put_back_stays_on_record_until_the_owner_ends_it() {
    for copy in [false, true] {
        for way in [Way::Finish, Way::Undo] {
            let case = Case::new();
            split(&case, copy);
            ended(&case, way);
        }
        let case = Case::new();
        split(&case, copy);
        case.converges(false);
    }
}

#[cfg(unix)]
#[test]
fn a_file_of_the_same_name_is_never_replaced_and_the_record_stays() {
    for way in [Way::Finish, Way::Undo] {
        let case = Case::new();
        split(&case, false);
        std::fs::write(case.next.join("beta/one"), "planted").unwrap();
        assert!(finish_or_undo(&case.db, &case.state, way).is_err());
        assert!(recover(&case.db, &case.state).is_err());
        assert!(home::pending(&case.db).unwrap().is_some());
        assert_eq!(files(&case.next)["beta/one"], "planted");
        assert_eq!(files(&case.home)["beta/one"], "third");
        assert_eq!(files(&case.next)["alpha/one"], "first");
        std::fs::remove_file(case.next.join("beta/one")).unwrap();
        ended(&case, way);
    }
}

#[test]
fn ending_a_move_stopped_itself_loses_nothing_and_ends_on_the_next_try() {
    for spot in [
        &BEFORE_PLACE,
        &BEFORE_CLEAR_SOURCE,
        &AFTER_CLAIM_ENTRY,
        &BEFORE_REMOVE_ENTRY,
    ] {
        for way in [Way::Finish, Way::Undo] {
            let case = Case::new();
            case.landed("alpha");
            crashed(spot, || {
                let _ = finish_or_undo(&case.db, &case.state, way);
            });
            assert!(home::pending(&case.db).unwrap().is_some());
            ended(&case, way);
        }
    }
}

#[test]
fn a_folder_in_neither_home_keeps_the_record_until_it_is_back() {
    for way in [Way::Finish, Way::Undo] {
        let case = Case::new();
        case.landed("alpha");
        let away = case.state.join("away");
        std::fs::rename(case.home.join("beta"), &away).unwrap();
        let refused = finish_or_undo(&case.db, &case.state, way).unwrap_err();
        assert_eq!(refused.0, "home_move_folder_missing");
        assert!(home::pending(&case.db).unwrap().is_some());
        let at = if way == Way::Finish {
            &case.next
        } else {
            &case.home
        };
        std::fs::rename(&away, at.join("beta")).unwrap();
        ended(&case, way);
    }
}

#[test]
fn a_new_home_that_may_not_be_recorded_keeps_the_record_and_can_be_undone() {
    let case = Case::new();
    case.landed("alpha");
    case.landed("beta");
    let settled = settle(&case.db, &case.next, Some(EXCHANGE), Ran::Through, None);
    assert_eq!(settled.unwrap().unwrap().refused.unwrap().0, "fs_scope");
    assert!(home::pending(&case.db).unwrap().is_some());
    let refused = finish_or_undo(&case.db, &case.next, Way::Finish).unwrap_err();
    assert_eq!(refused.0, "fs_scope");
    finish_or_undo(&case.db, &case.next, Way::Undo).unwrap();
    assert!(home::pending(&case.db).unwrap().is_none());
    assert_eq!(files(&case.home), every_file());
}

#[test]
fn a_rolled_back_move_is_forgotten_and_only_an_unmoved_one_is_dropped() {
    let case = Case::new();
    settle(&case.db, &case.state, Some(EXCHANGE), Ran::RolledBack, None).unwrap();
    assert!(home::pending(&case.db).unwrap().is_none());
    let case = Case::new();
    super::drop_unstarted(&case.db, &case.state).unwrap();
    assert!(home::pending(&case.db).unwrap().is_none());
    let case = Case::new();
    case.landed("alpha");
    super::drop_unstarted(&case.db, &case.state).unwrap();
    assert!(home::pending(&case.db).unwrap().is_some());
    assert!(case.next.join("alpha/one").is_file());
}

#[test]
fn a_copy_whose_source_cannot_be_cleared_or_restored_stays_on_record() {
    let case = Case::new();
    let from = hold(&case.home).unwrap();
    let to = hold(&case.next).unwrap();
    let changed = case.home.join("alpha/one");
    BEFORE_CLEAR_SOURCE.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || std::fs::write(changed, "edited").unwrap()));
    });
    FORCE_COPY.with(|cell| cell.set(true));
    let moved = move_folders(&from, &to, &["alpha".to_owned()], EXCHANGE);
    FORCE_COPY.with(|cell| cell.set(false));
    assert_eq!(moved.unwrap_err().0, "home_move_partial");
    let settled = settle(
        &case.db,
        &case.state,
        Some(EXCHANGE),
        Ran::Through,
        Some((&from, &to)),
    );
    assert!(settled.unwrap().unwrap().refused.is_some());
    assert!(finish_or_undo(&case.db, &case.state, Way::Undo).is_err());
    assert!(home::pending(&case.db).unwrap().is_some());
    assert_eq!(files(&case.home)["alpha/one"], "edited");
    assert_eq!(files(&case.next)["alpha/one"], "first");
}
