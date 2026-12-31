use super::FsCaps;
use kernel_storage::fs_home::{add, home, ticket::TICKETS, watch::HomeWatch};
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
    watch.refresh();
    let (advanced, _) = watch.folders();
    assert!(
        advanced > before,
        "a new folder must advance the home watch generation"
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

/// A folder outside every place a project is refused in: the system's temporary folder, or on
/// Windows, where that one lies in the user's application data, a folder of the user's own.
fn open_folder() -> tempfile::TempDir {
    let within = if cfg!(windows) {
        std::env::var_os("USERPROFILE").unwrap().into()
    } else {
        std::env::temp_dir()
    };
    tempfile::Builder::new()
        .prefix("kept")
        .tempdir_in(within)
        .unwrap()
}

#[test]
fn a_folder_kept_where_it_is_is_listed_with_the_homes_own_while_it_stands() {
    let temp = open_folder();
    let root = disk::canonicalize(temp.path()).unwrap();
    let (home_dir, data, outside) = (root.join("home"), root.join("data"), root.join("Ledger"));
    for folder in [
        &home_dir,
        &data,
        &outside,
        &home_dir.join("alpha"),
        &outside.join(".git"),
    ] {
        disk::create_dir(folder).unwrap();
    }
    let mut state = Connection::open_in_memory().unwrap();
    home::initialize(&state).unwrap();
    let tx = state.transaction().unwrap();
    home::set_home(&tx, &home_dir).unwrap();
    tx.commit().unwrap();
    let source = add::check(&home_dir, &data, outside.to_str().unwrap()).unwrap();
    add::keep(&state, &source).unwrap();

    let provider = FsCaps::new(&state, None, &TICKETS);
    let page = fs::Provide::watch_home(&provider, "projects", None, 10).unwrap();
    assert_eq!(page.folders, ["Ledger", "alpha"]);
    assert_eq!(page.repositories, ["Ledger"]);

    disk::remove_dir_all(&outside).unwrap();
    let page = fs::Provide::watch_home(&provider, "projects", None, 10).unwrap();
    assert_eq!(page.folders, ["alpha"]);
}
