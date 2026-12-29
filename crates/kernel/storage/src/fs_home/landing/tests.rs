use super::{FolderMark, MoveEnd, end, forget_end, keep_end, record, recorded};
use crate::fs_home::home;
use rusqlite::Connection;

fn store() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    home::initialize(&db).unwrap();
    db
}

const MARK: FolderMark = FolderMark {
    device: u64::MAX,
    inode: 7,
    made_ns: Some(9),
};

#[test]
fn a_mark_reads_back_for_its_own_move_and_goes_with_it() {
    let mut db = store();
    record(&db, 4, &MARK).unwrap();
    assert_eq!(recorded(&db, 4).unwrap(), Some(MARK));
    assert_eq!(recorded(&db, 5).unwrap(), None);
    let tx = db.transaction().unwrap();
    home::clear_project_pending(&tx, 5).unwrap();
    assert_eq!(recorded(&tx, 4).unwrap(), Some(MARK));
    home::clear_project_pending(&tx, 4).unwrap();
    assert_eq!(recorded(&tx, 4).unwrap(), None);
}

#[test]
fn a_folder_is_the_same_by_its_inode_with_its_device_or_the_time_it_was_made() {
    let other = |device, inode, made_ns| FolderMark {
        device,
        inode,
        made_ns,
    };
    for (mark, same) in [
        (MARK, true),
        (other(u64::MAX, 7, None), true),
        (other(u64::MAX, 7, Some(8)), true),
        (other(u64::MAX, 7, Some(10)), false),
        (other(1, 7, Some(9)), true),
        (other(1, 7, Some(8)), false),
        (other(1, 7, None), false),
        (other(u64::MAX, 8, Some(9)), false),
    ] {
        assert_eq!(MARK.same(&mark), same, "{mark:?}");
    }
    let unknown = other(1, 7, None);
    assert!(!unknown.same(&other(2, 7, None)));
}

#[test]
fn each_projects_last_end_is_kept_until_that_project_forgets_it() {
    let db = store();
    assert_eq!(end(&db, "p1").unwrap(), None);
    let ended = |project: &str, code: Option<&str>| MoveEnd {
        project: project.to_owned(),
        code: code.map(str::to_owned),
        at_ms: 3,
    };
    keep_end(&db, &ended("p1", Some("home_copy_failed"))).unwrap();
    keep_end(&db, &ended("p2", Some("home_copy_failed"))).unwrap();
    keep_end(&db, &ended("p2", None)).unwrap();
    let first = Some(ended("p1", Some("home_copy_failed")));
    assert_eq!(end(&db, "p1").unwrap(), first);
    assert_eq!(end(&db, "p2").unwrap(), Some(ended("p2", None)));
    forget_end(&db, "p2").unwrap();
    assert_eq!(end(&db, "p2").unwrap(), None);
    assert_eq!(end(&db, "p1").unwrap(), first);
}
