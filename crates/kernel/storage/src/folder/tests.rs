use super::*;

#[test]
fn a_path_names_each_folder_it_is_in_and_takes_another_last_part() {
    let folders: Vec<&[u8]> = folders_of(b"a/b/c").collect();
    assert_eq!(folders, [b"a".as_slice(), b"a/b"]);
    assert_eq!(beside(b"a/b/c", b"d"), b"a/b/d");
    assert_eq!(beside(b"c", b"d"), b"d");
}

#[cfg(unix)]
#[test]
fn a_path_that_could_leave_the_folder_is_refused() {
    let folder = tempfile::tempdir().expect("a folder");
    let below = Below::open(folder.path()).expect("open");
    for path in ["", ".", "..", "a/../b", "/a", "a//b", "a/", "a\0b"] {
        let refused = below.stood(path.as_bytes()).expect_err(path);
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput, "{path:?}");
        let refused = below.create(path.as_bytes()).expect_err(path);
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput, "{path:?}");
    }
}

#[cfg(unix)]
#[test]
fn only_the_names_below_the_folder_are_listed() {
    let outer = tempfile::tempdir().expect("a folder");
    let held = outer.path().join("held");
    std::fs::create_dir_all(held.join("a")).expect("made");
    let below = Below::open(&held).expect("open");
    let absolute = outer.path().to_str().expect("text");
    for path in [
        "..", "a/..", "a/../..", ".", absolute, "/", "a\0", "a//", "a/",
    ] {
        let refused = below.names(path.as_bytes()).expect_err(path);
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput, "{path:?}");
    }
    let names = below.names(b"").expect("the folder itself");
    let names: Vec<_> = names.into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, [b"a"]);
    assert_eq!(below.names(b"a").expect("a folder below"), []);
}

#[cfg(unix)]
#[test]
fn no_more_names_are_listed_than_asked_for() {
    let held = tempfile::tempdir().expect("a folder");
    for name in ["one", "two", "three"] {
        std::fs::create_dir(held.path().join(name)).expect("made");
    }
    let below = Below::open(held.path()).expect("open");
    for (most, listed) in [(0, 0), (1, 1), (3, 3), (4, 3)] {
        let names = below.names_up_to(b"", most).expect("listed");
        assert_eq!(names.len(), listed, "{most}");
    }
    let refused = below.names_up_to(b"a/..", 1).expect_err("a way out");
    assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
}

#[cfg(unix)]
#[test]
fn a_private_file_is_new_and_only_its_owner_has_rights_to_it() {
    use std::os::unix::fs::PermissionsExt;

    let folder = tempfile::tempdir().expect("a folder");
    let below = Below::open(folder.path()).expect("open");
    let file = below.create_private(b"lock").expect("made");
    let mode = file.metadata().expect("looked at").permissions().mode();
    assert_eq!(mode & 0o7777, 0o700);
    let taken = below.create_private(b"lock").expect_err("taken");
    assert_eq!(taken.kind(), std::io::ErrorKind::AlreadyExists);
}

#[cfg(unix)]
#[test]
fn a_disk_told_to_lack_both_one_step_renames_cannot_rename_a_folder() {
    let folder = tempfile::tempdir().expect("a folder");
    let below = Below::open(folder.path()).expect("open");
    below.make(b"own", |_| None).expect("made");
    let refused = lacking(&[Step::RenameNew, Step::Link], || {
        below.rename(b"own", &below, b"moved")
    });
    assert_eq!(
        refused.expect_err("refused").kind(),
        std::io::ErrorKind::NotADirectory
    );
    below.rename(b"own", &below, b"moved").expect("moved");
}
