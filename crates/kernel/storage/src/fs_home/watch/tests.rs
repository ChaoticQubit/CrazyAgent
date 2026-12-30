use super::{FOLDERS_MAX, HomeWatch, LOOK_AGAIN, may_change, scan};
use notify::event::{AccessKind, AccessMode, CreateKind, ModifyKind, RemoveKind};
use notify::{Event, EventKind, Watcher};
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
fn only_an_access_report_leaves_the_home_unread() {
    for kind in [
        AccessKind::Any,
        AccessKind::Read,
        AccessKind::Open(AccessMode::Any),
        AccessKind::Close(AccessMode::Read),
        AccessKind::Close(AccessMode::Write),
        AccessKind::Other,
    ] {
        let report = Ok(Event::new(EventKind::Access(kind)));
        assert!(!may_change(&report), "{kind:?}");
    }
    for kind in [
        EventKind::Any,
        EventKind::Create(CreateKind::Folder),
        EventKind::Modify(ModifyKind::Any),
        EventKind::Remove(RemoveKind::Folder),
        EventKind::Other,
    ] {
        assert!(may_change(&Ok(Event::new(kind))), "{kind:?}");
    }
    assert!(may_change(&Err(notify::Error::generic("overflow"))));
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

/// A watch the OS sends no more events. Input: its home. Output: the watch.
fn unwatched(home: &std::path::Path) -> HomeWatch {
    let mut watch = HomeWatch::start(home).unwrap();
    watch._watcher.unwatch(home).unwrap();
    watch
}

/// Makes a watch's list as old as one that is looked at again.
fn aged(watch: &HomeWatch) {
    let old = LOOK_AGAIN + std::time::Duration::from_millis(1);
    watch.lock().looked = std::time::Instant::now().checked_sub(old).unwrap();
}

#[test]
fn a_new_folder_is_listed_when_the_os_reports_nothing() {
    let (_temp, home) = home();
    let watch = unwatched(&home);
    let (before, _) = watch.folders();
    std::fs::create_dir(home.join("dropped")).unwrap();
    aged(&watch);
    let (after, folders) = watch.folders();
    assert!(after > before);
    assert_eq!(folders, vec!["dropped".to_owned()]);
}

#[test]
fn a_removed_home_is_seen_when_the_os_reports_nothing() {
    let (_temp, home) = home();
    let watch = unwatched(&home);
    assert!(watch.watching());
    std::fs::remove_dir(&home).unwrap();
    aged(&watch);
    assert!(!watch.watching());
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
