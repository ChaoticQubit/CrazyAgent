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

fn refused<T>(done: io::Result<T>) -> ErrorKind {
    done.err().expect("refused").kind()
}

#[test]
fn the_entries_of_a_folder_are_told_with_what_each_is() {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir_all(folder.path().join("in/ner")).expect("made");
    std::fs::write(folder.path().join("file"), "text").expect("written");
    let below = Below::open(folder.path()).expect("open");
    let mut entries = below.entries().expect("listed");
    entries.sort_by(|one, other| one.0.cmp(&other.0));
    let expected = [
        (b"file".to_vec(), Kind::File),
        (b"in".to_vec(), Kind::Folder),
    ];
    assert_eq!(entries, expected);
    assert_eq!(below.entries().expect("listed once more").len(), 2);
    assert_eq!(below.entries_up_to(1).expect("listed").len(), 1);
}

#[test]
fn a_look_tells_what_stands_there_and_an_open_file_whose_it_is() {
    let folder = tempfile::tempdir().expect("a folder");
    let at = |name: &str| folder.path().join(name);
    std::fs::create_dir(at("in")).expect("made");
    std::fs::write(at("in/file"), "text").expect("written");
    let below = Below::open(folder.path()).expect("open");
    let of = |path: &[u8]| below.look(path).expect("looked at").expect("there");

    let file = of(b"in/file");
    assert_eq!((file.kind, file.size, file.names), (Kind::File, 4, 1));
    assert!(file.is_own_file());
    assert_eq!(look(&at("in/file")).expect("looked at"), Some(file));
    let open = below.file(b"in/file").expect("opened").expect("a file");
    let open = about(&open).expect("told");
    assert_eq!(open.own, Some(true));
    assert_eq!(
        About {
            own: file.own,
            ..open
        },
        file
    );
    let another = About {
        own: Some(false),
        ..open
    };
    assert!(open.is_own_file() && !another.is_own_file());

    assert_eq!(of(b"in").kind, Kind::Folder);
    assert!(!of(b"in").is_own_file());
    let inside = below.inside(b"in").expect("opened").expect("there");
    assert_eq!(inside.about().expect("told").number, of(b"in").number);
    assert_eq!(inside.about().expect("told").disk, file.disk);
    for absent in [b"none".as_slice(), b"in/none", b"none/none"] {
        assert_eq!(below.look(absent).expect("looked at"), None);
    }
    assert_eq!(look(&at("none")).expect("looked at"), None);

    std::fs::hard_link(at("in/file"), at("second")).expect("linked");
    assert_eq!(of(b"in/file").names, 2);
    assert!(!of(b"in/file").is_own_file());
}

#[test]
fn a_write_shows_in_a_look_while_the_file_is_still_open() {
    use std::io::Write as _;

    let folder = tempfile::tempdir().expect("a folder");
    let below = Below::open(folder.path()).expect("open");
    let mut file = below.create(b"file").expect("made");
    let of = || below.look(b"file").expect("looked at").expect("there");
    let before = of();
    let later = (1..1_000_000).find_map(|size| {
        file.write_all(b"t").expect("written");
        let after = of();
        assert_eq!(after.size, size);
        (after.written > before.written && after.changed > before.changed).then_some(after)
    });
    let after = later.expect("a later time");
    assert_eq!(after.number, before.number);
}

#[test]
fn a_step_in_a_held_folder_tells_nothing_there_from_something_else_there() {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir_all(folder.path().join("in/ner")).expect("made");
    std::fs::write(folder.path().join("file"), "text").expect("written");
    let below = Below::open(folder.path()).expect("open");

    assert!(below.inside(b"in").expect("opened").is_some());
    assert!(below.inside(b"none").expect("looked for").is_none());
    assert_eq!(refused(below.inside(b"file")), ErrorKind::NotADirectory);
    assert!(below.plain(b"file").expect("opened").is_some());
    assert!(below.plain(b"none").expect("looked for").is_none());
    assert_eq!(refused(below.plain(b"in")), ErrorKind::InvalidData);

    let made = below.make_new(b"new").expect("made");
    made.make_new(b"er").expect("made in the new one");
    assert!(folder.path().join("new/er").is_dir());
    for taken in [b"new".as_slice(), b"file"] {
        assert_eq!(refused(below.make_new(taken)), ErrorKind::AlreadyExists);
    }
    for name in ["", ".", "..", "in/ner", "/in", "in/", "a\0"] {
        let name = name.as_bytes();
        for kind in [
            refused(below.inside(name)),
            refused(below.plain(name)),
            refused(below.make_new(name)),
            refused(below.exchange(name, &below, b"in")),
            refused(below.exchange(b"in", &below, name)),
        ] {
            assert_eq!(kind, ErrorKind::InvalidInput, "{name:?}");
        }
    }
    let itself = below.below(b"").expect("opened").expect("itself");
    assert!(itself.same_folder(&below).expect("told"));
    assert!(below.is_enterable(b"") && below.is_enterable(b"in"));
}

#[test]
fn a_file_and_a_folder_are_written_out() {
    use std::io::Write as _;

    let folder = tempfile::tempdir().expect("a folder");
    let below = Below::open(folder.path()).expect("open");
    let mut file = below.create(b"file").expect("made");
    file.write_all(b"text").expect("written");
    flush(&file).expect("the file");
    below.flush().expect("its name");
    below.flush_through().expect("all of it");
    let read = std::fs::read(folder.path().join("file")).expect("read");
    assert_eq!(read, b"text");
}

#[test]
fn a_folder_is_gone_through_and_what_is_not_named_is_not_entered() {
    let folder = tempfile::tempdir().expect("a folder");
    for path in ["a/b/c", "left/out"] {
        std::fs::create_dir_all(folder.path().join(path)).expect("made");
    }
    std::fs::write(folder.path().join("a/file"), "text").expect("written");
    let below = Below::open(folder.path()).expect("open");
    let gone_through = |mut left: usize| {
        let mut seen = Vec::new();
        let whole = below.walk(&mut left, &|| false, |path, entries| {
            let entries = entries.expect("listed");
            seen.push(String::from_utf8(path.to_vec()).expect("text"));
            let folders = entries.iter().filter(|(_, is_folder)| *is_folder);
            let into = folders.map(|(name, _)| name.clone());
            ControlFlow::<(), _>::Continue(into.filter(|name| name != b"left").collect())
        });
        (whole, seen)
    };
    let (whole, seen) = gone_through(usize::MAX);
    assert_eq!(whole, ControlFlow::Continue(true));
    assert_eq!(seen, ["", "a", "a/b", "a/b/c"]);
    assert_eq!(gone_through(3).0, ControlFlow::Continue(false));
}

#[test]
fn a_file_is_opened_by_its_path_and_nothing_else_is() {
    use std::io::Read as _;

    let folder = tempfile::tempdir().expect("a folder");
    let at = |name: &str| folder.path().join(name);
    std::fs::create_dir(at("in")).expect("made");
    std::fs::write(at("file"), "text").expect("written");
    for open in [plain, linked] {
        let mut text = String::new();
        let mut file = open(&at("file")).expect("opened");
        file.read_to_string(&mut text).expect("read");
        assert_eq!(text, "text");
        assert_eq!(refused(open(&at("in"))), ErrorKind::InvalidData);
        assert_eq!(refused(open(&at("none"))), ErrorKind::NotFound);
    }
}

#[test]
fn a_path_of_names_is_one_of_this_system() {
    let path = path_of(b"in/ner/file.jsonl").expect("names");
    assert_eq!(
        path,
        std::path::Path::new("in").join("ner").join("file.jsonl")
    );
}

#[cfg(unix)]
#[test]
fn a_link_or_a_pipe_is_never_taken_for_what_is_absent() {
    use std::os::unix::fs::symlink;

    let folder = tempfile::tempdir().expect("a folder");
    let at = |name: &str| folder.path().join(name);
    std::fs::create_dir(at("in")).expect("made");
    std::fs::write(at("file"), "text").expect("written");
    symlink(at("in"), at("to folder")).expect("a link");
    symlink(at("file"), at("to file")).expect("a link");
    symlink(at("none"), at("to nothing")).expect("a link");
    let pipe = std::process::Command::new("mkfifo")
        .arg(at("pipe"))
        .status();
    assert!(pipe.expect("mkfifo runs").success());
    let below = Below::open(folder.path()).expect("open");
    for name in ["to folder", "to file", "to nothing", "pipe"] {
        let name = name.as_bytes();
        refused(below.inside(name));
        refused(below.plain(name));
        assert_eq!(refused(below.make_new(name)), ErrorKind::AlreadyExists);
        let found = below.look(name).expect("looked at").expect("there");
        assert_eq!(found.kind, Kind::Other);
        let listed = below.entries().expect("listed");
        assert!(listed.contains(&(name.to_vec(), Kind::Other)), "{listed:?}");
    }
    let itself = look(&at("to nothing")).expect("looked at").expect("there");
    assert_eq!(itself.kind, Kind::Other);
    refused(plain(&at("to file")));
    linked(&at("to file")).expect("led to the file");
    for open in [plain, linked] {
        assert_eq!(refused(open(&at("pipe"))), ErrorKind::InvalidData);
    }
}

#[cfg(unix)]
#[test]
fn two_folders_are_exchanged_in_one_step() {
    let folder = tempfile::tempdir().expect("a folder");
    for path in ["one/git/first", "two/git/second"] {
        std::fs::create_dir_all(folder.path().join(path)).expect("made");
    }
    let below = Below::open(folder.path()).expect("open");
    let held = |name: &[u8]| below.inside(name).expect("opened").expect("there");
    let (one, two) = (held(b"one"), held(b"two"));
    one.exchange(b"git", &two, b"git").expect("exchanged");
    assert!(folder.path().join("one/git/second").is_dir());
    assert!(folder.path().join("two/git/first").is_dir());
    assert_eq!(
        refused(one.exchange(b"no", &two, b"git")),
        ErrorKind::NotFound
    );
    assert!(folder.path().join("two/git/first").is_dir());
}

#[test]
fn a_file_that_shares_its_bytes_is_one_of_its_own() {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::write(folder.path().join("from"), "text").expect("written");
    let below = Below::open(folder.path()).expect("open");
    let from = below.plain(b"from").expect("opened").expect("there");
    let shared = below.share(&from, b"to");
    if cfg!(target_os = "macos") {
        shared.expect("shared");
        std::fs::write(folder.path().join("from"), "another").expect("written");
        let to = std::fs::read(folder.path().join("to")).expect("read");
        assert_eq!(to, b"text");
        assert_eq!(refused(below.share(&from, b"to")), ErrorKind::AlreadyExists);
    } else {
        assert_eq!(refused(shared), ErrorKind::Unsupported);
        assert_eq!(below.look(b"to").expect("looked at"), None);
    }
}

#[cfg(unix)]
#[test]
fn a_folder_nobody_may_go_into_is_told() {
    use std::os::unix::fs::PermissionsExt as _;

    let folder = tempfile::tempdir().expect("a folder");
    let shut = folder.path().join("shut");
    std::fs::create_dir(&shut).expect("made");
    let below = Below::open(folder.path()).expect("open");
    let held = below.inside(b"shut").expect("opened").expect("there");
    for (mode, enterable) in [(0o000, false), (0o400, false), (0o100, true)] {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&shut, mode).expect("its rights");
        assert_eq!(below.is_enterable(b"shut"), enterable);
        assert_eq!(held.is_enterable(b""), enterable);
    }
    assert!(!below.is_enterable(b"none"));
}
