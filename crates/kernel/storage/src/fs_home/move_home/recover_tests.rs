use super::super::held::hold;
use super::super::home::{self, PendingHome};
use super::super::walk::{
    AFTER_CLAIM_ENTRY, BEFORE_CLEAR_SOURCE, BEFORE_PLACE, BEFORE_REMOVE_ENTRY, TestStep,
};
use super::{BETWEEN_SETTLE_TXS, FORCE_COPY, move_folders, move_one, recover, settle};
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
        settle(&case.db, &case.state, Some(EXCHANGE), true, None)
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
