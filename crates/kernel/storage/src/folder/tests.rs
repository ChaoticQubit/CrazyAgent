use super::*;

#[test]
fn a_path_names_each_folder_it_is_in_and_takes_another_last_part() {
    let folders: Vec<&[u8]> = folders_of(b"a/b/c").collect();
    assert_eq!(folders, [b"a".as_slice(), b"a/b"]);
    assert_eq!(beside(b"a/b/c", b"d"), b"a/b/d");
    assert_eq!(beside(b"c", b"d"), b"d");
}

#[test]
fn a_path_that_could_leave_the_folder_is_refused() {
    let folder = tempfile::tempdir().expect("a folder");
    let below = Below::open(folder.path()).expect("open");
    for path in ["", ".", "..", "a/../b", "/a", "a//b", "a/", "a\0b"] {
        let refused = below.stood(path.as_bytes()).expect_err(path);
        assert_eq!(refused.kind(), ErrorKind::InvalidInput, "{path:?}");
        let refused = below.create(path.as_bytes()).expect_err(path);
        assert_eq!(refused.kind(), ErrorKind::InvalidInput, "{path:?}");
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
    assert_eq!(taken.kind(), ErrorKind::AlreadyExists);
}

#[test]
fn an_open_file_tells_its_number_its_names_and_whether_it_is_private() {
    let folder = tempfile::tempdir().expect("a folder");
    let below = Below::open(folder.path()).expect("open");
    let usual = told(&below.create(b"usual").expect("made")).expect("told");
    let private = told(&below.create_private(b"private").expect("made")).expect("told");
    assert_eq!((usual.private, private.private), (false, true));
    assert_ne!(usual.number, private.number);
    let listed = below.names(b"").expect("listed");
    for (name, told) in [(b"usual".as_slice(), usual), (b"private", private)] {
        assert!(listed.contains(&(name.to_vec(), told.number)), "{listed:?}");
        assert_eq!(told.names, 1);
    }
    std::fs::hard_link(folder.path().join("usual"), folder.path().join("second")).expect("linked");
    let again = below.file(b"second").expect("opened").expect("a file");
    let again = told(&again).expect("told");
    assert_eq!((again.number, again.names), (usual.number, 2));
}

#[test]
fn a_file_moves_is_replaced_and_goes_and_a_taken_path_keeps_its_own() {
    let folder = tempfile::tempdir().expect("a folder");
    let at = |name: &str| std::fs::read_to_string(folder.path().join(name)).ok();
    let below = Below::open(folder.path()).expect("open");
    below.make(b"in/ner", |_| None).expect("made");
    std::fs::write(folder.path().join("one"), "one").expect("written");
    std::fs::write(folder.path().join("two"), "two").expect("written");
    let Stood::Thing(mark) = below.stood(b"one").expect("looked at") else {
        panic!("no file");
    };
    let taken = below.rename(b"one", &below, b"two").expect_err("taken");
    assert_eq!(taken.kind(), ErrorKind::AlreadyExists);
    assert_eq!(
        (at("one"), at("two")),
        (Some("one".into()), Some("two".into()))
    );
    let nowhere = below
        .rename(b"one", &below, b"no/one")
        .expect_err("no folder");
    assert_eq!(nowhere.kind(), ErrorKind::NotADirectory);
    let absent = below.rename(b"none", &below, b"new").expect_err("no file");
    assert_eq!(absent.kind(), ErrorKind::NotFound);

    below.rename(b"one", &below, b"in/ner/one").expect("moved");
    assert_eq!(
        below.stood(b"in/ner/one").expect("looked at"),
        Stood::Thing(mark)
    );
    below.list_again(b"in/ner/one", mark).expect("listed again");
    assert_eq!(
        below.stood(b"in/ner/one").expect("looked at"),
        Stood::Thing(mark)
    );
    below.replace(b"in/ner/one", b"two").expect("replaced");
    assert_eq!((at("in/ner/one"), at("two")), (None, Some("one".into())));

    let full = below.remove_empty(b"in").expect_err("not empty");
    assert_eq!(full.kind(), ErrorKind::DirectoryNotEmpty);
    below.remove_own(b"two").expect("removed");
    assert_eq!(below.stood(b"two").expect("looked at"), Stood::Nothing);
    below.create(b"in/ner/last").expect("made");
    below.make(b"in/empty/deep", |_| None).expect("made");
    below.remove_empty_all(b"in");
    assert_eq!(below.stood(b"in/empty").expect("looked at"), Stood::Nothing);
    assert!(matches!(below.stood(b"in/ner/last"), Ok(Stood::Thing(_))));
    below.remove_all_own(b"in").expect("removed");
    assert!(below.names(b"").expect("listed").is_empty());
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
        ErrorKind::NotADirectory
    );
    below.rename(b"own", &below, b"moved").expect("moved");
}
