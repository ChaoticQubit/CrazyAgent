use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use super::*;

fn text(file: &Path) -> String {
    String::from_utf8(read(file).expect("a private file")).expect("text")
}

/// Puts `words` in place of a file, by the way of the name beside it.
fn put(file: &Path, words: &str) -> io::Result<()> {
    replace(file, &file.with_extension("next"), |next| {
        next.write_all(words.as_bytes())
    })
}

/// A private folder two levels below a new one.
fn private_folder(top: &tempfile::TempDir) -> PathBuf {
    let folder = top.path().join("above").join("records");
    make_folder(&folder).expect("made");
    folder
}

#[test]
fn a_file_is_written_added_to_and_emptied_where_it_stands() {
    let top = tempfile::tempdir().expect("a folder");
    let folder = private_folder(&top);
    make_folder(&folder).expect("it is there");
    let file = folder.join("rows");
    for row in ["one\n", "two\n"] {
        append(&file)
            .and_then(|mut open| open.write_all(row.as_bytes()))
            .expect("added");
    }
    assert_eq!(text(&file), "one\ntwo\n");
    emptied(&file)
        .and_then(|mut open| open.write_all(b"new"))
        .expect("written");
    assert_eq!(text(&file), "new");
    fresh(&file, b"another").expect("written");
    assert_eq!(text(&file), "another");
    sync_folder(&folder).expect("on the disk");
}

#[test]
fn a_replacement_that_stops_half_way_loses_nothing_and_the_next_one_ends_it() {
    let top = tempfile::tempdir().expect("a folder");
    let folder = private_folder(&top);
    let file = folder.join("record.json");
    put(&file, "first").expect("written");
    let stopped = replace(&file, &folder.join("record.next"), |next| {
        next.write_all(b"a longer second that is never whole")?;
        Err(io::ErrorKind::StorageFull.into())
    });
    assert_eq!(
        stopped.expect_err("stopped").kind(),
        io::ErrorKind::StorageFull
    );
    assert_eq!(text(&file), "first");
    put(&file, "third").expect("written");
    assert_eq!(text(&file), "third");
    let left = fs::read_dir(&folder).expect("listed").count();
    assert_eq!(left, 1, "nothing stays beside it");
}

#[test]
fn a_file_that_is_not_there_is_told_apart_from_one_that_is_refused() {
    let top = tempfile::tempdir().expect("a folder");
    let folder = private_folder(&top);
    let absent = folder.join("absent");
    for refused in [opened(&absent), unlinked(&absent)] {
        assert_eq!(refused.expect_err("absent").kind(), io::ErrorKind::NotFound);
    }
    let file = folder.join("sign-in");
    fresh(&file, b"words").expect("written");
    let mut open = unlinked(&file).expect("opened");
    check(&open).expect("private");
    let mut words = String::new();
    open.read_to_string(&mut words).expect("read");
    assert_eq!(words, "words");
    fs::hard_link(&file, folder.join("second")).expect("linked");
    check(&open).expect_err("a second name");
}

#[cfg(unix)]
#[test]
fn a_private_file_and_folder_have_no_rights_for_others() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    let top = tempfile::tempdir().expect("a folder");
    let folder = private_folder(&top);
    let mode = |path: &Path| {
        let found = fs::symlink_metadata(path).expect("there");
        found.permissions().mode() & 0o7777
    };
    let at = |name: &str| folder.join(name);
    drop(append(&at("added")).expect("made"));
    drop(emptied(&at("emptied")).expect("made"));
    put(&at("replaced"), "a").expect("made");
    put(&at("replaced"), "b").expect("replaced");
    for name in ["added", "emptied", "replaced"] {
        assert_eq!(mode(&at(name)), 0o600, "{name}");
    }
    assert_eq!(mode(&folder), 0o700);
    assert_eq!(mode(&top.path().join("above")), 0o700);

    fs::write(top.path().join("the owner's"), "theirs").expect("written");
    symlink(top.path().join("the owner's"), at("link")).expect("a link");
    unlinked(&at("link")).expect_err("a link is not opened");
    fresh(&at("link"), b"ours").expect("written");
    assert_eq!(mode(&at("link")), 0o600);
    assert_eq!(text(&at("link")), "ours");
    assert_eq!(text(&top.path().join("the owner's")), "theirs");
}
