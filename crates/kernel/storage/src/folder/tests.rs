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
