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

#[test]
fn a_file_in_an_agents_home_is_written_anew_each_time() {
    let top = tempfile::tempdir().expect("a folder");
    let home = top.path().join("home");
    let nowhere = make_home(&home.join("below"));
    assert_eq!(nowhere.expect_err("absent").kind(), io::ErrorKind::NotFound);
    make_home(&home).expect("made");
    let again = make_home(&home).expect_err("it is there");
    assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
    fs::create_dir_all(home.join("skills/one")).expect("made");
    for file in [home.join("sign-in"), home.join("skills/one/SKILL.md")] {
        for words in ["the first words", "second"] {
            fresh_in_home(&home, &file, words.as_bytes()).expect("written");
            assert_eq!(fs::read_to_string(&file).expect("read"), words);
        }
    }
    let absent = fresh_in_home(&home, &home.join("no/file"), b"x");
    assert_eq!(absent.expect_err("absent").kind(), io::ErrorKind::NotFound);
    fresh_in_home(&home, &home.join("skills"), b"x").expect_err("a folder is there");
    assert!(home.join("skills/one/SKILL.md").is_file());
}

#[test]
fn a_file_of_a_home_is_removed_and_nothing_beside_it() {
    let top = tempfile::tempdir().expect("a folder");
    let home = top.path().join("home");
    make_home(&home).expect("made");
    let [gone, kept] = ["sign-in", "kept"].map(|name| home.join(name));
    for file in [&gone, &kept] {
        fresh_in_home(&home, file, b"words").expect("written");
    }
    remove_in_home(&home, &gone).expect("removed");
    let again = remove_in_home(&home, &gone).expect_err("it is gone");
    assert_eq!(again.kind(), io::ErrorKind::NotFound);
    assert_eq!(fs::read_to_string(&kept).expect("read"), "words");
}

#[test]
fn a_new_file_takes_no_place_and_keeps_the_time_it_is_given() {
    use std::io::Write as _;

    let top = tempfile::tempdir().expect("a folder");
    let (private, home) = (top.path().join("private"), top.path().join("home"));
    make_folder(&private).expect("made");
    make_home(&home).expect("made");
    let of_home = |file: &Path| new_file_in_home(&home, file);
    type Make<'a> = &'a dyn Fn(&Path) -> io::Result<fs::File>;
    let makers: [(&Path, Make); 2] = [(&private, &new_file), (&home, &of_home)];
    let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    for (folder, make) in makers {
        let file = folder.join("one");
        let mut made = make(&file).expect("made");
        made.write_all(b"words").expect("written");
        let times = fs::FileTimes::new().set_modified(long_ago);
        made.set_times(times).expect("set");
        made.sync_all().expect("on the disk");
        drop(made);
        let taken = make(&file).expect_err("it is there");
        assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&file).expect("read"), b"words");
        let found = fs::metadata(&file).expect("there");
        assert_eq!(found.modified().expect("a time"), long_ago);
    }
}

#[test]
fn a_folder_made_in_an_agents_home_takes_its_files() {
    let top = tempfile::tempdir().expect("a folder");
    let home = top.path().join("home");
    make_home(&home).expect("made");
    let folder = home.join("sessions").join("2026");
    for _ in 0..2 {
        make_folder_in_home(&home, &folder).expect("made or there");
    }
    fresh_in_home(&home, &folder.join("one.jsonl"), b"words").expect("written");
    assert_eq!(fs::read(folder.join("one.jsonl")).expect("read"), b"words");
    make_folder_in_home(&home, &folder.join("one.jsonl/below")).expect_err("a file is there");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for made in [home.join("sessions"), folder] {
            let mode = fs::metadata(made).expect("there").permissions().mode();
            assert_eq!(mode & 0o7777, 0o700);
        }
    }
}

#[test]
#[should_panic(expected = "the file is below the home")]
fn a_file_beside_an_agents_home_is_not_one_of_it() {
    let top = tempfile::tempdir().expect("a folder");
    let home = top.path().join("home");
    make_home(&home).expect("made");
    let _ = fresh_in_home(&home, &top.path().join("home-two"), b"x");
}

#[test]
fn a_way_that_leads_out_of_an_agents_home_is_not_one_of_it() {
    let top = tempfile::tempdir().expect("a folder");
    let home = top.path().join("home");
    make_home(&home).expect("made");
    let theirs = top.path().join("theirs");
    fs::write(&theirs, "kept").expect("written");
    for way in ["../theirs", "skills/../../theirs", ""] {
        let file = home.join(way);
        let written = std::panic::catch_unwind(|| fresh_in_home(&home, &file, b"x"));
        written.expect_err(way);
    }
    assert_eq!(fs::read_to_string(&theirs).expect("read"), "kept");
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
    let home = top.path().join("home");
    make_home(&home).expect("made");
    fresh_in_home(&home, &home.join("token"), b"a").expect("made");
    assert_eq!((mode(&home), mode(&home.join("token"))), (0o700, 0o600));

    fs::write(top.path().join("the owner's"), "theirs").expect("written");
    symlink(top.path().join("the owner's"), at("link")).expect("a link");
    unlinked(&at("link")).expect_err("a link is not opened");
    fresh(&at("link"), b"ours").expect("written");
    assert_eq!(mode(&at("link")), 0o600);
    assert_eq!(text(&at("link")), "ours");
    assert_eq!(text(&top.path().join("the owner's")), "theirs");
}
