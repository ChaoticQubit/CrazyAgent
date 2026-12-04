use super::FsCaps;
use kernel_storage::fs_home::{home, ticket::TICKETS, watch::HomeWatch};
use rusqlite::Connection;
use sdk::Refusal;
use sdk::generated::fs;
use std::fs as disk;
use std::path::{Path, PathBuf};

/// A canonical temp root for one row. Output: the temp guard and the canonical root.
fn temp_root() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = disk::canonicalize(temp.path()).unwrap();
    (temp, root)
}

/// Makes a canonical folder holding the given child folders, in the given order. Inputs:
/// the folder path and the child names. Output: the canonical folder.
fn folder_with(path: &Path, children: &[&str]) -> PathBuf {
    disk::create_dir(path).unwrap();
    let path = disk::canonicalize(path).unwrap();
    for child in children {
        disk::create_dir(path.join(child)).unwrap();
    }
    path
}

/// Opens a SQLite state file with the projects home tables, saving a home when given one.
/// Inputs: the state file and the home to save, if any. Output: the open connection.
fn state_at(path: &Path, saved: Option<&Path>) -> Connection {
    let mut state = Connection::open(path).unwrap();
    home::initialize(&state).unwrap();
    if let Some(saved) = saved {
        let tx = state.transaction().unwrap();
        home::set_home(&tx, saved).unwrap();
        tx.commit().unwrap();
    }
    state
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
fn watch_home_checks_the_page_size_before_reading_the_saved_home() {
    let (_temp, root) = temp_root();
    let state = Connection::open(root.join("state.sqlite")).unwrap();
    let provider = FsCaps::new(&state, None, &TICKETS);

    let zero = fs::Provide::watch_home(&provider, "projects", None, 0);
    assert_eq!(zero.unwrap_err(), rejected("fs_watch_invalid"));
    let over = u16::try_from(sdk::LIST_ITEMS_MAX + 1).unwrap();
    let too_many = fs::Provide::watch_home(&provider, "projects", None, over);
    assert_eq!(too_many.unwrap_err(), rejected("fs_watch_invalid"));

    let most = u16::try_from(sdk::LIST_ITEMS_MAX).unwrap();
    let unread = fs::Provide::watch_home(&provider, "projects", None, most);
    assert_eq!(unread.unwrap_err(), failed("fs_home_failed"));
}

#[test]
fn watch_home_without_a_saved_home_is_fs_home_unset() {
    let (_temp, root) = temp_root();
    let elsewhere = folder_with(&root.join("elsewhere"), &["alpha"]);
    let state = state_at(&root.join("state.sqlite"), None);
    let watch = HomeWatch::start(&elsewhere).unwrap();

    let unwatched = FsCaps::new(&state, None, &TICKETS);
    let reply = fs::Provide::watch_home(&unwatched, "projects", None, 2);
    assert_eq!(reply.unwrap_err(), failed("fs_home_unset"));

    let watched = FsCaps::new(&state, Some(&watch), &TICKETS);
    let reply = fs::Provide::watch_home(&watched, "projects", None, 2);
    assert_eq!(reply.unwrap_err(), failed("fs_home_unset"));
}

#[test]
fn watch_home_without_a_watch_pages_a_scan_of_the_saved_home() {
    let (_temp, root) = temp_root();
    let saved = folder_with(&root.join("home"), &["beta", "alpha"]);
    let state = state_at(&root.join("state.sqlite"), Some(&saved));
    let provider = FsCaps::new(&state, None, &TICKETS);

    let first = fs::Provide::watch_home(&provider, "projects", None, 1).unwrap();
    assert_eq!(first.folders, ["alpha"]);
    assert!(first.more);
    assert!(first.readable);
    assert_eq!(first.generation, 0);

    let second =
        fs::Provide::watch_home(&provider, "projects", Some("alpha".to_owned()), 1).unwrap();
    assert_eq!(second.folders, ["beta"]);
    assert!(!second.more);
    assert!(second.readable);
    assert_eq!(second.generation, 0);
}

#[test]
fn watch_home_scans_the_saved_home_past_a_watch_of_another_folder() {
    let (_temp, root) = temp_root();
    let saved = folder_with(&root.join("home"), &["alpha"]);
    let other = folder_with(&root.join("other"), &["zeta"]);
    let state = state_at(&root.join("state.sqlite"), Some(&saved));
    let watch = HomeWatch::start(&other).unwrap();
    assert!(watch.folders().0 > 0);

    let provider = FsCaps::new(&state, Some(&watch), &TICKETS);
    let max = u16::try_from(sdk::LIST_ITEMS_MAX).unwrap();
    let page = fs::Provide::watch_home(&provider, "projects", None, max).unwrap();
    assert_eq!(page.folders, ["alpha"]);
    assert!(!page.more);
    assert!(page.readable);
    assert_eq!(page.generation, 0);
}

#[test]
fn watch_home_reports_an_unreadable_saved_home_with_no_folders() {
    let (_temp, root) = temp_root();
    let saved = folder_with(&root.join("home"), &[]);
    let state = state_at(&root.join("state.sqlite"), Some(&saved));
    disk::remove_dir(&saved).unwrap();

    let provider = FsCaps::new(&state, None, &TICKETS);
    let page = fs::Provide::watch_home(&provider, "projects", None, 2).unwrap();
    assert!(page.folders.is_empty());
    assert!(!page.more);
    assert!(!page.readable);
    assert_eq!(page.generation, 0);
}

#[test]
fn the_watch_provider_refuses_the_home_move_with_fs_scope() {
    let (_temp, root) = temp_root();
    let state = state_at(&root.join("state.sqlite"), None);
    let provider = FsCaps::new(&state, None, &TICKETS);

    let moved = fs::Provide::move_home(&provider, "projects", fs::Pick::from_kernel(1));
    assert_eq!(moved.unwrap_err(), rejected("fs_scope"));
}

#[test]
fn watch_home_without_a_watch_scans_each_page_again() {
    let (_temp, root) = temp_root();
    let saved = folder_with(&root.join("home"), &["a", "b"]);
    let state = state_at(&root.join("state.sqlite"), Some(&saved));
    let provider = FsCaps::new(&state, None, &TICKETS);

    let first = fs::Provide::watch_home(&provider, "projects", None, 1).unwrap();
    assert_eq!(first.folders, ["a"], "the first page must start the scan");
    assert!(first.more);
    assert_eq!(first.generation, 0);

    disk::create_dir(saved.join("aa")).unwrap();
    let second = fs::Provide::watch_home(&provider, "projects", Some("a".to_owned()), 1).unwrap();
    assert_eq!(
        second.folders,
        ["aa"],
        "without a live watch the next page must scan the home again"
    );
    assert_eq!(second.generation, 0);
}
