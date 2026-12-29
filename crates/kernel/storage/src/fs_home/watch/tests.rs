use super::{FOLDERS_MAX, HomeWatch, WAIT_MS_MAX, scan};
use std::path::PathBuf;

/// A canonical, empty projects home in a fresh temp folder. Output: the guard and the home.
fn home() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(temp.path()).unwrap().join("home");
    std::fs::create_dir(&home).unwrap();
    (temp, home)
}

#[test]
fn a_home_of_513_folders_reads_the_first_512_in_name_order() {
    let (_temp, home) = home();
    let names: Vec<String> = (0..=FOLDERS_MAX).map(|n| format!("p{n:04}")).collect();
    for name in &names {
        std::fs::create_dir(home.join(name)).unwrap();
    }
    let scanned = scan(&home).unwrap();
    assert_eq!(scanned, names[..FOLDERS_MAX].to_vec());
    let watch = HomeWatch::start(&home).unwrap();
    let (_, folders) = watch.folders();
    assert_eq!(folders, names[..FOLDERS_MAX].to_vec());
}

#[test]
fn links_files_and_dot_folders_are_not_listed() {
    let (_temp, home) = home();
    std::fs::create_dir(home.join("real")).unwrap();
    std::fs::create_dir(home.join(".copying")).unwrap();
    std::fs::write(home.join("note.txt"), "x").unwrap();
    #[cfg(unix)]
    {
        let outside = home.parent().unwrap().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, home.join("linked")).unwrap();
    }
    assert_eq!(scan(&home).unwrap(), vec!["real".to_owned()]);
    let watch = HomeWatch::start(&home).unwrap();
    assert_eq!(watch.folders().1, vec!["real".to_owned()]);
}

#[test]
fn a_new_folder_raises_the_generation_and_is_listed() {
    let (_temp, home) = home();
    let watch = HomeWatch::start(&home).unwrap();
    let (before, folders) = watch.folders();
    assert!(folders.is_empty());
    std::fs::create_dir(home.join("added")).unwrap();
    watch.refresh();
    let (after, folders) = watch.folders();
    assert!(after > before);
    assert_eq!(folders, vec!["added".to_owned()]);
    assert_eq!(watch.wait_changed(before, 0).unwrap(), after);
}

#[test]
fn a_wait_longer_than_30_seconds_is_refused() {
    let (_temp, home) = home();
    let watch = HomeWatch::start(&home).unwrap();
    let refused = watch.wait_changed(0, WAIT_MS_MAX + 1).unwrap_err();
    assert_eq!(refused.0, "fs_watch_invalid");
}

#[test]
fn a_removed_home_reads_unreadable() {
    let (_temp, home) = home();
    let watch = HomeWatch::start(&home).unwrap();
    assert!(watch.watching());
    std::fs::remove_dir(&home).unwrap();
    watch.refresh();
    assert!(!watch.watching());
    assert_eq!(scan(&home).unwrap_err().0, "fs_watch_unreadable");
}

/// The full waits a folder event gets: macOS hands events over more than a minute late while
/// other programs change many files.
const EVENT_WAITS: usize = 8;

#[test]
fn an_os_folder_event_wakes_a_waiter_with_no_refresh() {
    let (_temp, home) = home();
    let watch = HomeWatch::start(&home).unwrap();
    let (before, _) = watch.folders();
    std::fs::create_dir(home.join("dropped")).unwrap();
    let woke = (0..EVENT_WAITS).any(|_| watch.wait_changed(before, WAIT_MS_MAX).unwrap() > before);
    assert!(woke, "no folder event came");
    assert_eq!(watch.folders().1, vec!["dropped".to_owned()]);
}

/// A home holding `good` and the named folder. Input: the other folder's name. Output: the
/// guard and the home.
#[cfg(unix)]
fn home_beside_good(other: &str) -> (tempfile::TempDir, PathBuf) {
    let (temp, home) = home();
    std::fs::create_dir(home.join("good")).unwrap();
    std::fs::create_dir(home.join(other)).unwrap();
    (temp, home)
}

#[cfg(unix)]
#[test]
fn a_folder_with_a_backslash_is_not_listed() {
    let (_temp, home) = home_beside_good("a\\b");
    assert_eq!(scan(&home).unwrap(), vec!["good".to_owned()]);
    let watch = HomeWatch::start(&home).unwrap();
    assert_eq!(watch.folders().1, vec!["good".to_owned()]);
}

#[cfg(target_os = "macos")]
#[test]
fn a_folder_name_past_255_bytes_is_not_listed() {
    let long = "€".repeat(100);
    assert_eq!(long.len(), 300);
    let (_temp, home) = home_beside_good(&long);
    assert_eq!(scan(&home).unwrap(), vec!["good".to_owned()]);
    let watch = HomeWatch::start(&home).unwrap();
    assert_eq!(watch.folders().1, vec!["good".to_owned()]);
}
