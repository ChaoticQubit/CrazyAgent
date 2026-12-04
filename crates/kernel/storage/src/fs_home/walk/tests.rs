use super::super::copy::ADD_STAGING;
use super::super::icloud::fake;
use super::super::platform::Tree;
use super::{
    BEFORE_REFILL_FOLDER, BEFORE_WRITABLE_FOLDER, Spot, fill_tree, make_writable_but, move_by_copy,
    restore, sweep,
};
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// A fresh canonical temp folder. Output: its guard and its path.
fn base() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let path = fs::canonicalize(temp.path()).unwrap();
    (temp, path)
}

/// Opens a folder as a home move holds it, then takes it as a tree through a second
/// handle. Input: the folder. Output: the tree.
fn tree(folder: &Path) -> Tree {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let held = rustix::fs::open(folder, flags, Mode::empty()).unwrap();
    Tree::held(&held, folder).unwrap()
}

/// A named entry in an open tree. Inputs: the tree and the name. Output: the spot.
fn spot<'a>(folder: &'a Tree, name: &'a str) -> Spot<'a> {
    Spot {
        folder,
        name: OsStr::new(name),
    }
}

/// The names in a folder, sorted. Input: the folder. Output: the names.
fn names(folder: &Path) -> Vec<String> {
    let mut names = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    names.sort();
    names
}

/// The permission bits of an entry, a link not followed. Input: the path. Output: the bits.
fn bits(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

/// Gives an entry the permission bits. Inputs: the path and the bits.
fn set_bits(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_move_by_copy_lands_an_exact_copy_and_clears_the_source() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir_all(source.join("sub")).unwrap();
    fs::write(source.join("sub/a.txt"), "a\n").unwrap();
    fs::write(source.join("b.txt"), "b\n").unwrap();
    set_bits(&source.join("b.txt"), 0o640);
    std::os::unix::fs::symlink("sub/a.txt", source.join("link")).unwrap();
    set_bits(&source.join("sub"), 0o750);
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(moved, Ok(()));
    let landed = base.join("dst");
    assert_eq!(fs::read_to_string(landed.join("sub/a.txt")).unwrap(), "a\n");
    assert_eq!(fs::read_to_string(landed.join("b.txt")).unwrap(), "b\n");
    assert_eq!(bits(&landed.join("b.txt")), 0o640);
    assert_eq!(bits(&landed.join("sub")), 0o750);
    assert_eq!(
        fs::read_link(landed.join("link")).unwrap(),
        Path::new("sub/a.txt")
    );
    assert!(
        fs::symlink_metadata(&source).is_err(),
        "the source is cleared"
    );
    assert_eq!(names(&base), ["dst"], "no staging folder is left");
}

#[test]
fn a_restore_puts_the_copy_back_over_its_source_and_removes_the_copy() {
    let (_temp, base) = base();
    let (copy, source) = (base.join("copy"), base.join("source"));
    fs::create_dir_all(copy.join("ro")).unwrap();
    fs::write(copy.join("ro/kept.txt"), "kept\n").unwrap();
    fs::write(copy.join("top.txt"), "top\n").unwrap();
    set_bits(&copy.join("ro"), 0o500);
    fs::create_dir(&source).unwrap();
    fs::write(source.join("top.txt"), "top\n").unwrap();
    let parent = tree(&base);
    let restored = restore(spot(&parent, "copy"), spot(&parent, "source")).map_err(|e| e.0);
    let ro = bits(&source.join("ro"));
    set_bits(&source.join("ro"), 0o755);
    assert_eq!(restored, Ok(()));
    assert_eq!(
        fs::read_to_string(source.join("ro/kept.txt")).unwrap(),
        "kept\n"
    );
    assert_eq!(fs::read_to_string(source.join("top.txt")).unwrap(), "top\n");
    assert_eq!(ro, 0o500, "the refilled folder took the copy's mode");
    assert!(fs::symlink_metadata(&copy).is_err(), "the copy is removed");
}

#[test]
fn the_staging_sweep_removes_only_wanted_folders_and_follows_no_link() {
    let (_temp, base) = base();
    let home = base.join("home");
    let staging = home.join(".crazyagent-adding-0123456789abcdef");
    fs::create_dir_all(staging.join("deep")).unwrap();
    fs::write(staging.join("deep/a.txt"), "a\n").unwrap();
    set_bits(&staging.join("deep"), 0o500);
    fs::create_dir_all(home.join("site")).unwrap();
    fs::write(home.join(".crazyagent-adding-file"), "not a folder\n").unwrap();
    let outside = base.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep.txt"), "keep\n").unwrap();
    std::os::unix::fs::symlink(&outside, home.join(".crazyagent-adding-link")).unwrap();
    let wanted = |name: &str| name.starts_with(ADD_STAGING);
    assert_eq!(sweep(&tree(&home), &wanted), 1);
    assert!(!staging.exists());
    assert!(home.join("site").is_dir());
    assert!(home.join(".crazyagent-adding-file").is_file());
    assert_eq!(
        fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "keep\n"
    );
}

/// A folder swapped for a link to an owner folder after the walk that makes a tree
/// writable listed it, and before it touched it, is never walked through: the folder the
/// link names and the folders in it keep their modes.
#[test]
fn making_a_tree_writable_never_walks_through_a_folder_swapped_for_a_link() {
    let (_temp, base) = base();
    let (root, outside) = (base.join("tree"), base.join("outside"));
    fs::create_dir_all(root.join("a")).unwrap();
    fs::create_dir_all(outside.join("kept")).unwrap();
    set_bits(&outside.join("kept"), 0o500);
    set_bits(&outside, 0o555);
    set_bits(&root, 0o555);
    let (swapped, target) = (root.join("a"), outside.clone());
    BEFORE_WRITABLE_FOLDER.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || {
            fs::remove_dir(&swapped).unwrap();
            std::os::unix::fs::symlink(&target, &swapped).unwrap();
        }));
    });
    let made = make_writable_but(&tree(&root), &[]);
    let (kept, named) = (bits(&outside.join("kept")), bits(&outside));
    set_bits(&outside, 0o755);
    set_bits(&outside.join("kept"), 0o755);
    assert_eq!(kept, 0o500, "a folder behind the link was opened up");
    assert_eq!(named, 0o555, "the folder the link names was opened up");
    assert!(made.is_ok(), "{made:?}");
    assert_eq!(bits(&root), 0o755, "the tree's root was opened up");
}

/// A refill that puts a moved folder back never writes through a folder of its target
/// swapped for a link after the refill found it there: nothing lands behind the link, the
/// folder the link names keeps its mode, and the refill answers `home_copy_entry_swapped`.
#[test]
fn a_refill_never_writes_through_a_target_folder_swapped_for_a_link() {
    let (_temp, base) = base();
    let (copy, target, outside) = (base.join("copy"), base.join("source"), base.join("outside"));
    fs::create_dir_all(copy.join("sub")).unwrap();
    fs::write(copy.join("sub/new.txt"), "copied\n").unwrap();
    set_bits(&copy.join("sub"), 0o750);
    fs::create_dir_all(target.join("sub")).unwrap();
    fs::create_dir(&outside).unwrap();
    set_bits(&outside, 0o755);
    let (swapped, named) = (target.join("sub"), outside.clone());
    BEFORE_REFILL_FOLDER.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || {
            fs::remove_dir(&swapped).unwrap();
            std::os::unix::fs::symlink(&named, &swapped).unwrap();
        }));
    });
    let parent = tree(&base);
    let filled = fill_tree(spot(&parent, "copy"), spot(&parent, "source"));
    assert!(
        fs::symlink_metadata(outside.join("new.txt")).is_err(),
        "a file landed behind the link"
    );
    assert_eq!(
        bits(&outside),
        0o755,
        "the folder the link names took a mode"
    );
    assert_eq!(filled.unwrap_err().0, "home_copy_entry_swapped");
}

#[test]
fn a_source_entry_only_in_icloud_is_refused_and_nothing_moves() {
    fake::placeholders();
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("cloud.txt"), "cloud\n").unwrap();
    set_bits(&source.join("cloud.txt"), fake::MODE);
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(moved, Err("home_icloud_not_downloaded".to_owned()));
    assert_eq!(names(&base), ["src"], "no destination and no staging");
    assert_eq!(names(&source), ["cloud.txt"]);
}
