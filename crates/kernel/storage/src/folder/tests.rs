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

#[cfg(unix)]
#[test]
fn a_touched_folder_reads_as_one_whose_content_changed_last() {
    use std::os::unix::fs::MetadataExt as _;

    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(folder.path().join("a")).expect("a folder");
    let below = Below::open(folder.path()).expect("open");
    below.set_mode(b"a", 0o700).expect("its rights");
    below.touch(b"a").expect("touched");
    let found = std::fs::metadata(folder.path().join("a")).expect("its times");
    assert_eq!(
        (found.ctime(), found.ctime_nsec()),
        (found.mtime(), found.mtime_nsec())
    );
    assert_eq!(below.names(b"a").expect("its names"), []);
}

#[test]
fn a_folder_is_the_same_only_as_itself() {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir_all(folder.path().join("a")).expect("made");
    std::fs::create_dir_all(folder.path().join("b")).expect("made");
    let below = Below::open(folder.path()).expect("open");
    let held = |name: &[u8]| below.below(name).expect("open").expect("a folder");
    assert!(held(b"a").same_folder(&held(b"a")).expect("told"));
    assert!(!held(b"a").same_folder(&held(b"b")).expect("told"));
    #[cfg(windows)]
    assert!(held(b"a").same_folder(&held(b"A")).expect("told"));
}

#[test]
fn a_path_into_a_moved_folder_names_the_new_place_and_another_stays() {
    let outer = tempfile::tempdir().expect("a folder");
    let (from, to) = (outer.path().join("from"), outer.path().join("to"));
    let written = |path: &std::path::Path| path.to_str().expect("text").replace('\\', "/");
    let line = format!("{}/.git/worktrees/a", written(&from));
    let next = moved(line.as_bytes(), &from, &to).expect("held");
    let expected = format!("{}/.git/worktrees/a", written(&to));
    assert_eq!(next, Some(expected.into_bytes()));
    let other = format!("{}/x", written(outer.path()));
    assert_eq!(moved(other.as_bytes(), &from, &to).expect("held"), None);
    holds(b".claude-plugin/plugin.json").expect("plain names");
}

#[cfg(unix)]
#[test]
fn a_name_that_is_not_text_moves_as_it_is() {
    let (from, to) = (std::path::Path::new("/from"), std::path::Path::new("/to"));
    let next = moved(b"/from/a\xff", from, to).expect("held");
    assert_eq!(next, Some(b"/to/a\xff".to_vec()));
}

#[cfg(windows)]
#[test]
fn a_name_windows_cannot_hold_is_refused_by_name() {
    let (from, to) = (
        std::path::Path::new(r"C:\from"),
        std::path::Path::new(r"C:\to"),
    );
    for name in ["a:b", "a.", "a ", "CON", "a?b"] {
        let refused = holds(format!("in/{name}").as_bytes()).expect_err(name);
        assert_eq!(refused.kind(), ErrorKind::InvalidInput);
        assert!(refused.to_string().contains(name), "{refused}");
        let line = format!("C:/from/{name}");
        let refused = moved(line.as_bytes(), from, to).expect_err(name);
        assert_eq!(refused.kind(), ErrorKind::InvalidInput);
    }
    let refused = moved(b"C:/from/a\xff", from, to).expect_err("not text");
    assert_eq!(refused.kind(), ErrorKind::InvalidInput);
    for (from, to) in [(r"\\?\C:\from", r"C:\to"), (r"C:\from", r"\\?\C:\to")] {
        let refused = moved(b"C:/from/a", from.as_ref(), to.as_ref()).expect_err(from);
        assert_eq!(refused.kind(), ErrorKind::InvalidInput);
    }
}
