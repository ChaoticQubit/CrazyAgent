use super::FsCaps;
use kernel_storage::fs_home::{home, ticket::TICKETS, watch::HomeWatch};
use rusqlite::Connection;
use sdk::generated::fs;
use std::fs as disk;

#[test]
fn watch_home_pages_the_saved_homes_live_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let root = disk::canonicalize(temp.path()).unwrap();
    let home_dir = root.join("home");
    disk::create_dir(&home_dir).unwrap();
    let home_dir = disk::canonicalize(&home_dir).unwrap();
    disk::create_dir(home_dir.join("beta")).unwrap();
    disk::create_dir(home_dir.join("alpha")).unwrap();

    let state_path = root.join("state.sqlite");
    let mut state = Connection::open(&state_path).unwrap();
    home::initialize(&state).unwrap();
    let tx = state.transaction().unwrap();
    home::set_home(&tx, &home_dir).unwrap();
    tx.commit().unwrap();
    drop(state);

    let state = Connection::open(&state_path).unwrap();
    let saved_home = home::home(&state).unwrap().expect("reload the saved home");
    assert_eq!(saved_home, home_dir);
    let watch = HomeWatch::start(&saved_home).unwrap();
    let (before, initial) = watch.folders();
    assert_eq!(initial, ["alpha", "beta"]);

    disk::create_dir(saved_home.join("gamma")).unwrap();
    let advanced = watch.wait_changed(before, 5000).unwrap();
    assert!(
        advanced > before,
        "the native folder event must advance the home watch generation"
    );

    let provider = FsCaps::new(&state, Some(&watch), &TICKETS);
    let first = fs::Provide::watch_home(&provider, "projects", None, 2).unwrap();
    assert_eq!(first.folders, ["alpha", "beta"]);
    assert!(first.more);
    assert!(first.readable);
    assert_eq!(first.generation, advanced);

    let second =
        fs::Provide::watch_home(&provider, "projects", Some("beta".to_owned()), 2).unwrap();
    assert_eq!(second.folders, ["gamma"]);
    assert!(!second.more);
    assert!(second.readable);
    assert_eq!(second.generation, advanced);
}
