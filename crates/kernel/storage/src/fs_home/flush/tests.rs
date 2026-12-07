use super::super::copy::ADD_STAGING;
use super::super::platform::Tree;
use super::super::walk::{
    BEFORE_CLEAR_SOURCE, BEFORE_RESTORE_CLEAR, Spot, TestStep, move_by_copy, restore,
};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread::LocalKey;

/// A temp folder holding the folder `from` with two files. Output: its guard, its path and
/// the path as an open tree.
fn case() -> (tempfile::TempDir, PathBuf, Tree) {
    let temp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(temp.path()).unwrap();
    fs::create_dir_all(base.join("from/sub")).unwrap();
    fs::write(base.join("from/a.txt"), "a\n").unwrap();
    fs::write(base.join("from/sub/b.txt"), "b\n").unwrap();
    let held = fs::File::open(&base).unwrap().into();
    let tree = Tree::held(&held, &base).unwrap();
    (temp, base, tree)
}

/// Puts a socket, which no flush can open, at a path once a walk reaches the step. Inputs:
/// the step and the path.
fn socket_at(step: &'static LocalKey<TestStep>, path: PathBuf) {
    let bind = move || drop(std::os::unix::net::UnixListener::bind(path).unwrap());
    step.with(|slot| *slot.borrow_mut() = Some(Box::new(bind)));
}

/// Checks that the folder `from` holds its two files and nothing else. Input: the temp folder.
fn whole(base: &Path) {
    let from = base.join("from");
    let names = |folder: &Path| {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(&from), ["a.txt", "sub"]);
    assert_eq!(names(&from.join("sub")), ["b.txt"]);
    assert_eq!(fs::read_to_string(from.join("a.txt")).unwrap(), "a\n");
    assert_eq!(fs::read_to_string(from.join("sub/b.txt")).unwrap(), "b\n");
}

/// A named entry in an open tree. Inputs: the tree and the name. Output: the spot.
fn spot<'a>(folder: &'a Tree, name: &'a str) -> Spot<'a> {
    Spot {
        folder,
        name: OsStr::new(name),
    }
}

#[test]
fn a_move_whose_copy_cannot_be_flushed_keeps_the_whole_source() {
    let (_temp, base, tree) = case();
    socket_at(&BEFORE_CLEAR_SOURCE, base.join("to/sub/s"));
    let moved = move_by_copy(spot(&tree, "from"), spot(&tree, "to"), ADD_STAGING);
    assert_eq!(
        moved.map_err(|error| error.0),
        Err("home_move_source_left".to_owned())
    );
    whole(&base);
}

#[test]
fn a_rollback_whose_source_cannot_be_flushed_keeps_the_whole_copy() {
    let (_temp, base, tree) = case();
    socket_at(&BEFORE_RESTORE_CLEAR, base.join("to/sub/s"));
    let restored = restore(spot(&tree, "from"), spot(&tree, "to"));
    assert_eq!(
        restored.map_err(|error| error.0),
        Err("home_move_partial".to_owned())
    );
    whole(&base);
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_with_no_flush_of_its_own_passes_and_such_a_file_fails() {
    let proc = fs::File::open("/proc").unwrap();
    let no_flush = Some(rustix::io::Errno::INVAL.raw_os_error());
    assert_eq!(proc.sync_all().unwrap_err().raw_os_error(), no_flush);
    let tree = Tree::held(&proc.into(), Path::new("/proc")).unwrap();
    let flush = |name: &str| {
        let name = OsStr::new(name);
        let entry = tree.folder().entry(name).unwrap();
        let flushed = tree.folder().flush(name, &entry);
        flushed.map_err(|error| error.raw_os_error())
    };
    assert_eq!(flush("fs"), Ok(()));
    assert_eq!(flush("version"), Err(no_flush));
    tree.flush_last().unwrap();
}
