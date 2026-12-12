use super::super::copy::{ADD_STAGING, COPY_BOUNDS, CopyProgress, STAMP_SETTLE};
#[cfg(unix)]
use super::super::icloud::fake;
use super::super::platform::Tree;
#[cfg(windows)]
use super::super::platform::fake as cloud_fake;
#[cfg(windows)]
use super::super::platform::{SourceFolder, TargetFolder};
use super::{
    AFTER_CLAIM_ENTRY, BEFORE_CHECK_ENTRY, BEFORE_CLAIM_ENTRY, BEFORE_CLEAR_SOURCE, BEFORE_PLACE,
    BEFORE_REMOVE_ENTRY, BEFORE_RESTORE_CLEAR, CLAIM_PREFIX, CLOCK_AHEAD, ClockReset, Spot,
    Verified, move_by_copy, restore, verify_within,
};
#[cfg(unix)]
use super::{
    BEFORE_REFILL_FOLDER, BEFORE_WRITABLE_FOLDER, fill_tree, make_writable_but, sweep, unclaim,
};
use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
#[cfg(unix)]
use std::time::UNIX_EPOCH;
use std::time::{Duration, SystemTime};

/// A fresh canonical temp folder. Output: its guard and its path.
fn base() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let path = fs::canonicalize(temp.path()).unwrap();
    (temp, path)
}

/// Opens a folder as a home move holds it, then takes it as a tree through a second
/// handle. Input: the folder. Output: the tree.
#[cfg(unix)]
fn tree(folder: &Path) -> Tree {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let held = rustix::fs::open(folder, flags, Mode::empty()).unwrap();
    Tree::held(&held, folder).unwrap()
}

/// Holds a folder as a home move holds it on Windows, then takes it as a tree from the held
/// handle. Input: the folder. Output: the tree.
#[cfg(windows)]
fn tree(folder: &Path) -> Tree {
    let held = super::super::held::hold(folder).unwrap();
    Tree::held(&held.handle, &held.path).unwrap()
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
#[cfg(unix)]
fn bits(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

/// Gives an entry the permission bits. Inputs: the path and the bits.
#[cfg(unix)]
fn set_bits(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Sets a file's modify time an hour before the one its last write gave it. Input: the
/// file.
fn back_an_hour(path: &Path) {
    let written = fs::metadata(path).unwrap().modified().unwrap();
    set_modified(path, written - Duration::from_secs(3600));
}

/// Sets a file's modify time an hour after the one its last write gave it, so a check
/// within that hour reads it as recent. Input: the file.
fn ahead_an_hour(path: &Path) {
    let written = fs::metadata(path).unwrap().modified().unwrap();
    set_modified(path, written + Duration::from_secs(3600));
}

/// Gives a file a modify time. Inputs: the file and the time.
fn set_modified(path: &Path, time: SystemTime) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

/// Checks the twin folders `src` and `copy` of an open folder. Input: the folder. Output:
/// what the check proved.
fn check_twins(parent: &Tree) -> Verified {
    verify_within(
        spot(parent, "src"),
        spot(parent, "copy"),
        COPY_BOUNDS,
        &CopyProgress::default(),
        &[],
    )
    .map_err(|error| error.0)
    .unwrap()
}

/// Makes the folders `src` and `copy` in a folder, each holding the same files. Inputs: the
/// folder and the files' names. Output: none.
fn twin_folders(base: &Path, files: &[&str]) {
    for side in ["src", "copy"] {
        fs::create_dir(base.join(side)).unwrap();
        for file in files {
            fs::write(base.join(side).join(file), "same\n").unwrap();
        }
    }
}

#[cfg(unix)]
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

#[cfg(unix)]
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

#[cfg(unix)]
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
#[cfg(unix)]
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
#[cfg(unix)]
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

#[cfg(unix)]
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

#[test]
fn a_source_entry_whose_landed_copy_is_gone_is_kept_and_the_move_reports_source_left() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), "a\n").unwrap();
    back_an_hour(&source.join("a.txt"));
    let landed = base.join("dst").join("a.txt");
    BEFORE_CLEAR_SOURCE.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || fs::remove_file(&landed).unwrap()));
    });
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(
        moved,
        Err("home_move_source_left".to_owned()),
        "a source file whose landed copy went is kept"
    );
    assert_eq!(fs::read_to_string(source.join("a.txt")).unwrap(), "a\n");
}

#[cfg(unix)]
#[test]
fn a_link_whose_target_cannot_be_read_on_either_side_is_unverified() {
    let (_temp, base) = base();
    twin_folders(&base, &[]);
    let links = [base.join("src/l"), base.join("copy/l")];
    for link in &links {
        std::os::unix::fs::symlink("target", link).unwrap();
    }
    BEFORE_CHECK_ENTRY.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || {
            for link in &links {
                fs::remove_file(link).unwrap();
                fs::write(link, "").unwrap();
            }
        }));
    });
    let parent = tree(&base);
    let checked = verify_within(
        spot(&parent, "src"),
        spot(&parent, "copy"),
        COPY_BOUNDS,
        &CopyProgress::default(),
        &[],
    )
    .map(|_| ())
    .map_err(|error| error.0);
    assert_eq!(
        checked,
        Err("home_copy_unverified".to_owned()),
        "a link no side can read back is unverified"
    );
}

#[test]
fn a_recent_entry_stays_unproven_however_long_its_check_takes() {
    let _clock = ClockReset;
    let (_temp, base) = base();
    twin_folders(&base, &["recent.txt"]);
    ahead_an_hour(&base.join("src/recent.txt"));
    BEFORE_CHECK_ENTRY.with(|step| {
        *step.borrow_mut() = Some(Box::new(|| {
            let ahead = Duration::from_secs(3600) + STAMP_SETTLE + Duration::from_secs(1);
            CLOCK_AHEAD.with(|clock| clock.set(ahead));
        }));
    });
    let verified = check_twins(&tree(&base));
    assert_eq!(
        verified.unproven(Path::new("recent.txt")),
        Some(true),
        "a recent entry stays unproven however long its check takes"
    );
}

#[cfg(unix)]
#[test]
fn a_rollback_keeps_an_entry_added_to_the_copy_after_its_check_and_reports_partial() {
    let (_temp, base) = base();
    let (copy, source) = (base.join("copy"), base.join("source"));
    fs::create_dir_all(copy.join("ro")).unwrap();
    fs::write(copy.join("ro/kept.txt"), "kept\n").unwrap();
    set_bits(&copy.join("ro"), 0o500);
    fs::create_dir(&source).unwrap();
    let late = copy.join("late.txt");
    let written = late.clone();
    BEFORE_RESTORE_CLEAR.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || fs::write(&written, "late\n").unwrap()));
    });
    let parent = tree(&base);
    let restored = restore(spot(&parent, "copy"), spot(&parent, "source")).map_err(|e| e.0);
    set_bits(&source.join("ro"), 0o755);
    assert_eq!(
        restored,
        Err("home_move_partial".to_owned()),
        "an entry added to the copy after its check is kept"
    );
    assert!(late.is_file(), "the late entry was removed");
}

#[test]
fn rename_onto_an_empty_folder_is_refused_and_keeps_it() {
    let (_temp, base) = base();
    fs::create_dir(base.join("a")).unwrap();
    fs::write(base.join("a/marker"), "m\n").unwrap();
    fs::create_dir(base.join("b")).unwrap();
    let parent = tree(&base);
    let renamed = parent.folder().rename(OsStr::new("a"), OsStr::new("b"));
    assert_eq!(
        renamed.map_err(|e| e.kind()),
        Err(std::io::ErrorKind::AlreadyExists),
        "a rename never replaces an empty folder"
    );
    assert!(base.join("a/marker").is_file());
    assert!(names(&base.join("b")).is_empty());
}

#[test]
fn a_folder_raced_in_at_the_name_is_kept_and_the_copy_reports_destination_exists() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), "a\n").unwrap();
    let raced = base.join("dst");
    let made = raced.clone();
    BEFORE_PLACE.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || fs::create_dir(&made).unwrap()));
    });
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(
        moved,
        Err("home_destination_exists".to_owned()),
        "a folder raced in at the name is kept"
    );
    assert!(raced.is_dir() && names(&raced).is_empty());
    assert_eq!(fs::read_to_string(source.join("a.txt")).unwrap(), "a\n");
    assert_eq!(names(&base), ["dst", "src"], "no staging folder is left");
}

#[test]
fn an_entry_written_now_is_unproven_and_one_an_hour_old_is_proven() {
    let (_temp, base) = base();
    twin_folders(&base, &["now.txt", "old.txt"]);
    ahead_an_hour(&base.join("src/now.txt"));
    back_an_hour(&base.join("src/old.txt"));
    let parent = tree(&base);
    assert_eq!(
        check_twins(&parent).unproven(Path::new("now.txt")),
        Some(true),
        "an entry written now is unproven"
    );
    let _clock = ClockReset;
    CLOCK_AHEAD.with(|clock| clock.set(STAMP_SETTLE + Duration::from_secs(1)));
    assert_eq!(
        check_twins(&parent).unproven(Path::new("old.txt")),
        Some(false),
        "an entry an hour old is proven"
    );
}

#[cfg(unix)]
#[test]
fn a_link_whose_text_differs_only_by_a_trailing_slash_is_unverified() {
    let (_temp, base) = base();
    twin_folders(&base, &[]);
    std::os::unix::fs::symlink("a", base.join("src/l")).unwrap();
    std::os::unix::fs::symlink("a/", base.join("copy/l")).unwrap();
    let parent = tree(&base);
    let checked = verify_within(
        spot(&parent, "src"),
        spot(&parent, "copy"),
        COPY_BOUNDS,
        &CopyProgress::default(),
        &[],
    )
    .map(|_| ())
    .map_err(|error| error.0);
    assert_eq!(
        checked,
        Err("home_copy_unverified".to_owned()),
        "link text that differs only by a trailing slash is unverified"
    );
}

#[cfg(unix)]
#[test]
fn a_second_restore_after_a_late_entry_clears_the_copy() {
    let (_temp, base) = base();
    let (copy, source) = (base.join("copy"), base.join("source"));
    fs::create_dir_all(copy.join("ro")).unwrap();
    fs::write(copy.join("ro/kept.txt"), "kept\n").unwrap();
    set_bits(&copy.join("ro"), 0o500);
    fs::create_dir(&source).unwrap();
    let written = copy.join("late.txt");
    BEFORE_RESTORE_CLEAR.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || fs::write(&written, "late\n").unwrap()));
    });
    let parent = tree(&base);
    let first = restore(spot(&parent, "copy"), spot(&parent, "source")).map_err(|e| e.0);
    let second = restore(spot(&parent, "copy"), spot(&parent, "source")).map_err(|e| e.0);
    set_bits(&source.join("ro"), 0o755);
    assert_eq!(
        first,
        Err("home_move_partial".to_owned()),
        "the first restore keeps the late entry and reports partial"
    );
    assert_eq!(
        second,
        Ok(()),
        "a second restore after a late entry clears the copy"
    );
    assert!(fs::symlink_metadata(&copy).is_err(), "the copy is removed");
    assert_eq!(
        fs::read_to_string(source.join("late.txt")).unwrap(),
        "late\n"
    );
    assert_eq!(
        fs::read_to_string(source.join("ro/kept.txt")).unwrap(),
        "kept\n"
    );
}

#[cfg(unix)]
#[test]
fn an_entry_changed_now_is_unproven_however_old_its_modify_time() {
    use std::os::unix::fs::MetadataExt;
    let (_temp, base) = base();
    let file = base.join("touched.txt");
    fs::write(&file, "same\n").unwrap();
    back_an_hour(&file);
    let parent = tree(&base);
    let stamp = spot(&parent, "touched.txt")
        .entry()
        .unwrap()
        .stamp()
        .unwrap();
    let metadata = fs::symlink_metadata(&file).unwrap();
    let changed = UNIX_EPOCH
        + Duration::new(
            u64::try_from(metadata.ctime()).unwrap(),
            u32::try_from(metadata.ctime_nsec()).unwrap(),
        );
    assert!(
        stamp.modified_since(changed + Duration::from_secs(1), STAMP_SETTLE),
        "an entry changed within the window stays unproven however old its modify time"
    );
    assert!(
        !stamp.modified_since(
            changed + STAMP_SETTLE + Duration::from_secs(1),
            STAMP_SETTLE
        ),
        "it is proven once the window passed"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_landed_copy_rewritten_with_its_modify_time_restored_keeps_the_source() {
    use std::os::unix::fs::MetadataExt;
    let _clock = ClockReset;
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), "aaaa\n").unwrap();
    back_an_hour(&source.join("a.txt"));
    CLOCK_AHEAD.with(|clock| clock.set(STAMP_SETTLE + Duration::from_secs(1)));
    let landed = base.join("dst/a.txt");
    BEFORE_CLEAR_SOURCE.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || {
            let before = fs::symlink_metadata(&landed).unwrap();
            fs::write(&landed, "bbbb\n").unwrap();
            set_modified(&landed, before.modified().unwrap());
            let after = fs::symlink_metadata(&landed).unwrap();
            assert_eq!(
                (after.ino(), after.len()),
                (before.ino(), before.len()),
                "the landed copy is rewritten in place at its length"
            );
        }));
    });
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(
        moved,
        Err("home_move_source_left".to_owned()),
        "a landed copy changed after the check keeps the source"
    );
    assert_eq!(fs::read_to_string(source.join("a.txt")).unwrap(), "aaaa\n");
}

#[cfg(unix)]
#[test]
fn a_landed_copy_written_within_the_window_keeps_its_entry_unproven_however_settled_its_source() {
    use std::os::unix::fs::MetadataExt;
    let manifest = fs::canonicalize(env!("CARGO_MANIFEST_DIR")).unwrap();
    let crate_folder = tree(&manifest);
    let source = spot(&crate_folder, "Cargo.toml").entry().unwrap();
    let (_temp, base) = base();
    fs::write(base.join("landed.txt"), "same\n").unwrap();
    let parent = tree(&base);
    let landed = spot(&parent, "landed.txt").entry().unwrap();
    let written = fs::symlink_metadata(base.join("landed.txt")).unwrap();
    let seen = UNIX_EPOCH
        + Duration::new(
            u64::try_from(written.ctime()).unwrap(),
            u32::try_from(written.ctime_nsec()).unwrap(),
        )
        + Duration::from_secs(1);
    assert!(
        !source.stamp().unwrap().modified_since(seen, STAMP_SETTLE),
        "the source fixture is settled at the check"
    );
    let mut verified = Verified::default();
    verified.record(Path::new("landed.txt"), &source, &landed, seen);
    assert_eq!(
        verified.unproven(Path::new("landed.txt")),
        Some(true),
        "a landed copy written within the window keeps its entry unproven however settled its source"
    );
}

/// Saves `text` over a file the way an editor does: written beside it, then renamed over
/// it, so the name holds a new entry. Inputs: the file and the text.
fn save_over(path: &Path, text: &str) {
    let beside = path.with_extension("tmp");
    fs::write(&beside, text).unwrap();
    fs::rename(&beside, path).unwrap();
}

/// The entries inside each claim folder of a folder, by name with their text. Input: the
/// folder. Output: them, sorted.
fn claimed_in(folder: &Path) -> Vec<(OsString, String)> {
    let mut found = Vec::new();
    for name in names(folder) {
        let claim = folder.join(&name);
        if name.starts_with(CLAIM_PREFIX) && claim.is_dir() {
            for inner in names(&claim) {
                let text = fs::read_to_string(claim.join(&inner)).unwrap();
                found.push((OsString::from(inner), text));
            }
        }
    }
    found.sort();
    found
}

/// Swaps a copy's staging folder in a folder for a racer's folder holding a marker, as a
/// process that replaced it before placement would. Input: the folder. Output: the staging
/// name.
fn swap_staging(base: &Path) -> String {
    let name = names(base)
        .into_iter()
        .find(|name| name.starts_with(ADD_STAGING))
        .unwrap();
    fs::rename(base.join(&name), base.join("aside")).unwrap();
    fs::create_dir(base.join(&name)).unwrap();
    fs::write(base.join(&name).join("marker"), "racer\n").unwrap();
    name
}

#[test]
fn an_entry_saved_over_after_its_check_is_kept_and_the_move_reports_source_left() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), "a\n").unwrap();
    let saved = source.join("a.txt");
    BEFORE_REMOVE_ENTRY.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || save_over(&saved, "new\n")));
    });
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(
        moved,
        Err("home_move_source_left".to_owned()),
        "an entry saved over after its check is kept"
    );
    assert_eq!(
        fs::read_to_string(source.join("a.txt")).ok().as_deref(),
        Some("new\n"),
        "the saved entry stays at its name"
    );
    assert_eq!(
        fs::read_to_string(base.join("dst/a.txt")).unwrap(),
        "a\n",
        "the copy holds the checked version"
    );
}

#[test]
fn a_restore_keeps_a_copy_entry_saved_over_after_its_check() {
    let (_temp, base) = base();
    let (copy, source) = (base.join("copy"), base.join("source"));
    fs::create_dir(&copy).unwrap();
    fs::write(copy.join("top.txt"), "top\n").unwrap();
    fs::create_dir(&source).unwrap();
    let saved = copy.join("top.txt");
    BEFORE_REMOVE_ENTRY.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || save_over(&saved, "new\n")));
    });
    let parent = tree(&base);
    let restored = restore(spot(&parent, "copy"), spot(&parent, "source")).map_err(|e| e.0);
    assert_eq!(
        restored,
        Err("home_move_partial".to_owned()),
        "a copy entry saved over after its check is kept"
    );
    assert_eq!(
        fs::read_to_string(copy.join("top.txt")).ok().as_deref(),
        Some("new\n"),
        "the saved entry stays at its name"
    );
    assert_eq!(
        fs::read_to_string(source.join("top.txt")).unwrap(),
        "top\n",
        "the source holds the checked version"
    );
}

#[test]
fn an_entry_saved_over_before_its_claim_is_kept_and_the_move_reports_source_left() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), "a\n").unwrap();
    let _clock = ClockReset;
    CLOCK_AHEAD.with(|clock| clock.set(STAMP_SETTLE + Duration::from_secs(1)));
    let saved = source.join("a.txt");
    BEFORE_CLAIM_ENTRY.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || save_over(&saved, "new\n")));
    });
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(
        moved,
        Err("home_move_source_left".to_owned()),
        "a proven entry saved over before its claim is kept"
    );
    assert_eq!(
        fs::read_to_string(source.join("a.txt")).ok().as_deref(),
        Some("new\n"),
        "the saved entry stays at its name"
    );
}

#[test]
fn a_put_back_refused_by_a_new_file_keeps_both_and_the_claim_folder() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), "old\n").unwrap();
    let (written, twin) = (source.join("a.txt"), base.join("dst").join("a.txt"));
    AFTER_CLAIM_ENTRY.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || {
            fs::remove_file(&twin).unwrap();
            fs::write(&written, "new\n").unwrap();
        }));
    });
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(
        moved,
        Err("home_move_source_left".to_owned()),
        "a put-back refused by a new file reports source left"
    );
    assert_eq!(
        fs::read_to_string(source.join("a.txt")).ok().as_deref(),
        Some("new\n"),
        "the new file stays at the name"
    );
    assert_eq!(
        claimed_in(&source),
        [(OsString::from("a.txt"), "old\n".to_owned())],
        "the claimed entry stays whole in its claim folder"
    );
}

#[test]
fn a_folder_made_in_the_source_after_the_check_is_kept() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), "a\n").unwrap();
    let late = source.join("late");
    let made = late.clone();
    BEFORE_CLEAR_SOURCE.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || fs::create_dir(&made).unwrap()));
    });
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(
        moved,
        Err("home_move_source_left".to_owned()),
        "a folder made in the source after the check is kept"
    );
    assert!(late.is_dir(), "the folder made after the check stays");
}

#[test]
fn a_source_folder_whose_landed_twin_went_is_kept() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir_all(source.join("empty")).unwrap();
    let twin = base.join("dst").join("empty");
    BEFORE_CLEAR_SOURCE.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || fs::remove_dir(&twin).unwrap()));
    });
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(
        moved,
        Err("home_move_source_left".to_owned()),
        "a source folder whose landed twin went is kept"
    );
    assert!(
        source.join("empty").is_dir(),
        "the folder whose twin went stays"
    );
}

#[test]
fn a_folder_swapped_in_at_the_staging_name_is_never_published() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), "a\n").unwrap();
    let racer = base.clone();
    BEFORE_PLACE.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || {
            swap_staging(&racer);
        }));
    });
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(
        moved,
        Err("home_copy_unverified".to_owned()),
        "a folder swapped in at the staging name is never taken as the checked copy"
    );
    assert_eq!(
        fs::read_to_string(source.join("a.txt")).unwrap(),
        "a\n",
        "the source stays whole"
    );
    assert!(
        base.join("dst/marker").is_file(),
        "the racer's folder at the name is kept"
    );
}

#[test]
fn a_failed_copy_removes_no_folder_it_did_not_make() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a.txt"), "a\n").unwrap();
    let swapped = Rc::new(RefCell::new(None));
    let (racer, seen) = (base.clone(), Rc::clone(&swapped));
    BEFORE_PLACE.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || {
            *seen.borrow_mut() = Some(swap_staging(&racer));
            fs::create_dir(racer.join("dst")).unwrap();
        }));
    });
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(
        moved,
        Err("home_destination_exists".to_owned()),
        "a folder raced in at the name stops the copy"
    );
    let staging = swapped.borrow().clone().unwrap();
    assert!(
        base.join(staging).join("marker").is_file(),
        "a failed copy keeps the racer's folder at its staging name"
    );
}

#[cfg(unix)]
#[test]
fn unclaim_puts_each_claimed_entry_back_and_leaves_other_names() {
    let (_temp, base) = base();
    let source = base.join("src");
    let top = source.join(format!("{CLAIM_PREFIX}0123456789abcdef"));
    let deep = source
        .join("sub")
        .join(format!("{CLAIM_PREFIX}fedcba9876543210"));
    let foreign = source.join(format!("{CLAIM_PREFIX}NOTHEX"));
    let shaped = source.join(format!("{CLAIM_PREFIX}00112233445566ff"));
    for folder in [&top, &deep, &foreign] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(top.join("a.txt"), "a\n").unwrap();
    fs::write(deep.join("b.txt"), "b\n").unwrap();
    fs::write(foreign.join("c.txt"), "c\n").unwrap();
    fs::write(&shaped, "file\n").unwrap();
    let parent = tree(&base);
    let unclaimed = unclaim(spot(&parent, "src")).map_err(|error| error.0);
    assert_eq!(unclaimed, Ok(()), "every claimed entry has a free name");
    assert_eq!(
        fs::read_to_string(source.join("a.txt")).ok().as_deref(),
        Some("a\n"),
        "an entry claimed at the top goes back to its name"
    );
    assert_eq!(
        fs::read_to_string(source.join("sub/b.txt")).ok().as_deref(),
        Some("b\n"),
        "an entry claimed below goes back to its name"
    );
    assert!(
        fs::symlink_metadata(&top).is_err() && fs::symlink_metadata(&deep).is_err(),
        "each emptied claim folder is removed"
    );
    assert_eq!(
        fs::read_to_string(foreign.join("c.txt")).unwrap(),
        "c\n",
        "a folder of another shape is left as it is"
    );
    assert_eq!(
        fs::read_to_string(&shaped).unwrap(),
        "file\n",
        "a file named like a claim folder is left as it is"
    );
}

#[cfg(unix)]
#[test]
fn a_restore_puts_a_leftover_claimed_entry_back_before_it_refills() {
    let (_temp, base) = base();
    let (copy, source) = (base.join("copy"), base.join("source"));
    let claim = copy.join(format!("{CLAIM_PREFIX}0123456789abcdef"));
    fs::create_dir_all(&claim).unwrap();
    fs::write(claim.join("top.txt"), "top\n").unwrap();
    fs::create_dir(&source).unwrap();
    let parent = tree(&base);
    let restored = restore(spot(&parent, "copy"), spot(&parent, "source")).map_err(|e| e.0);
    assert_eq!(
        restored,
        Ok(()),
        "a restore after a stopped removal finishes"
    );
    assert_eq!(
        fs::read_to_string(source.join("top.txt")).ok().as_deref(),
        Some("top\n"),
        "the claimed entry lands at its name"
    );
    assert!(
        names(&source)
            .iter()
            .all(|name| !name.starts_with(CLAIM_PREFIX)),
        "no claim folder is refilled into the source"
    );
    assert!(fs::symlink_metadata(&copy).is_err(), "the copy is removed");
}

#[cfg(unix)]
#[test]
fn a_claim_folder_under_a_folder_it_cannot_read_stops_the_move_before_any_copy() {
    let (_temp, base) = base();
    let source = base.join("src");
    let locked = source.join("locked");
    let claim = locked.join(format!("{CLAIM_PREFIX}0123456789abcdef"));
    fs::create_dir_all(&claim).unwrap();
    fs::write(source.join("a.txt"), "a\n").unwrap();
    fs::write(claim.join("b.txt"), "b\n").unwrap();
    set_bits(&locked, 0o000);
    let readable = fs::read_dir(&locked).is_ok();
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    set_bits(&locked, 0o755);
    if readable && rustix::process::geteuid().is_root() {
        return;
    }
    assert!(
        !readable,
        "this user reads a 000 folder, so the row proves nothing"
    );
    assert_eq!(
        moved,
        Err("home_move_source_left".to_owned()),
        "a claim folder under a folder it cannot read stops the move"
    );
    assert_eq!(
        names(&base),
        ["src"],
        "nothing is copied and no staging folder stays"
    );
    assert_eq!(
        fs::read_to_string(claim.join("b.txt")).ok().as_deref(),
        Some("b\n"),
        "the claim folder stays whole"
    );
    assert_eq!(
        fs::read_to_string(source.join("a.txt")).ok().as_deref(),
        Some("a\n"),
        "the source stays whole"
    );
}

#[cfg(unix)]
#[test]
fn a_claim_folder_in_a_folder_it_can_list_but_not_search_stops_the_move_before_any_copy() {
    let (_temp, base) = base();
    let source = base.join("src");
    let listed = source.join("listed");
    let claim = listed.join(format!("{CLAIM_PREFIX}0123456789abcdef"));
    fs::create_dir_all(&claim).unwrap();
    fs::write(source.join("a.txt"), "a\n").unwrap();
    fs::write(claim.join("b.txt"), "b\n").unwrap();
    set_bits(&listed, 0o400);
    let listable = fs::read_dir(&listed).is_ok();
    let searchable = fs::symlink_metadata(&claim).is_ok();
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    set_bits(&listed, 0o755);
    if searchable && rustix::process::geteuid().is_root() {
        return;
    }
    assert!(
        listable && !searchable,
        "this user cannot list a 0o400 folder or can search it, so the row proves nothing"
    );
    assert_eq!(
        moved,
        Err("home_move_source_left".to_owned()),
        "a claim folder in a folder it can list but not search stops the move"
    );
    assert_eq!(
        names(&base),
        ["src"],
        "nothing is copied and no staging folder stays"
    );
    assert_eq!(
        fs::read_to_string(claim.join("b.txt")).ok().as_deref(),
        Some("b\n"),
        "the claim folder stays whole"
    );
    assert_eq!(
        fs::read_to_string(source.join("a.txt")).ok().as_deref(),
        Some("a\n"),
        "the source stays whole"
    );
}

#[cfg(unix)]
#[test]
fn a_setuid_or_setgid_file_lands_without_either_bit() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("u"), "u\n").unwrap();
    fs::write(source.join("g"), "g\n").unwrap();
    set_bits(&source.join("u"), 0o4755);
    set_bits(&source.join("g"), 0o2755);
    assert_eq!(
        bits(&source.join("u")),
        0o4755,
        "the source kept its setuid bit"
    );
    assert_eq!(
        bits(&source.join("g")),
        0o2755,
        "the source kept its setgid bit"
    );
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(moved, Ok(()));
    let landed = base.join("dst");
    assert_eq!(
        bits(&landed.join("u")),
        0o755,
        "the copy kept the setuid bit"
    );
    assert_eq!(
        bits(&landed.join("g")),
        0o755,
        "the copy kept the setgid bit"
    );
}

#[cfg(unix)]
#[test]
fn a_setgid_sticky_folder_keeps_both_bits() {
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir_all(source.join("shared")).unwrap();
    set_bits(&source.join("shared"), 0o3775);
    assert_eq!(
        bits(&source.join("shared")),
        0o3775,
        "the source kept both bits"
    );
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(moved, Ok(()));
    assert_eq!(bits(&base.join("dst/shared")), 0o3775);
}

#[cfg(target_os = "macos")]
#[test]
fn a_setuid_file_copied_without_a_clone_lands_without_setuid() {
    super::super::platform::CLONE_REFUSED.with(|refused| refused.set(true));
    let (_temp, base) = base();
    let source = base.join("src");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("u"), "u\n").unwrap();
    set_bits(&source.join("u"), 0o4755);
    assert_eq!(
        bits(&source.join("u")),
        0o4755,
        "the source kept its setuid bit"
    );
    let parent = tree(&base);
    let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map_err(|error| error.0);
    assert_eq!(moved, Ok(()));
    assert_eq!(
        fs::read_to_string(base.join("dst/u")).unwrap(),
        "u\n",
        "the fallback wrote the bytes"
    );
    assert_eq!(
        bits(&base.join("dst/u")),
        0o755,
        "the fallback kept the setuid bit"
    );
}

#[cfg(windows)]
#[test]
fn a_file_copy_that_fails_after_its_create_leaves_nothing_at_the_name() {
    const ERROR_LOCK_VIOLATION: i32 = 33;
    let (_temp, base) = base();
    fs::create_dir(base.join("src")).unwrap();
    fs::create_dir(base.join("dst")).unwrap();
    fs::write(base.join("src/a.txt"), "a\n").unwrap();
    let locked = fs::File::open(base.join("src/a.txt")).unwrap();
    crazyagent_win_sandbox::private::lock(&locked).unwrap();
    let (from, into) = (tree(&base.join("src")), tree(&base.join("dst")));
    let seen = from.folder().own().unwrap();
    let folder = SourceFolder::open(&from, Path::new(""), &seen).unwrap();
    let entry = folder.entry(OsStr::new("a.txt")).unwrap();
    let target = TargetFolder::open(&into, Path::new("")).unwrap();
    let copied = folder.copy_file(OsStr::new("a.txt"), &entry, &target);
    assert_eq!(
        copied.map_err(|e| e.raw_os_error()),
        Err(Some(ERROR_LOCK_VIOLATION)),
        "a read the lock refuses fails the copy with its own error"
    );
    assert!(
        names(&base.join("dst")).is_empty(),
        "a copy that failed after its create leaves nothing at the name"
    );
    drop(locked);
    assert_eq!(fs::read_to_string(base.join("src/a.txt")).unwrap(), "a\n");
}

/// Gives an entry the readonly attribute, the Windows twin of taking its write bits.
/// Input: the path. Output: none.
#[cfg(windows)]
fn read_only(path: &Path) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(path, permissions).unwrap();
}

#[cfg(windows)]
#[test]
fn a_file_replaced_between_listing_and_read_is_unverified_on_windows() {
    let (_temp, base) = base();
    twin_folders(&base, &["a.txt"]);
    let (listed, aside) = (base.join("src/a.txt"), base.join("src/aside.txt"));
    BEFORE_CHECK_ENTRY.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || {
            fs::rename(&listed, &aside).unwrap();
            fs::write(&listed, "same\n").unwrap();
        }));
    });
    let parent = tree(&base);
    let checked = verify_within(
        spot(&parent, "src"),
        spot(&parent, "copy"),
        COPY_BOUNDS,
        &CopyProgress::default(),
        &[],
    )
    .map(|_| ())
    .map_err(|error| error.0);
    assert_eq!(
        checked,
        Err("home_copy_unverified".to_owned()),
        "a file replaced between its listing and its read is never taken as checked"
    );
}

#[cfg(windows)]
#[test]
fn a_rollback_keeps_an_entry_added_to_a_readonly_copy_on_windows() {
    let (_temp, base) = base();
    let (copy, source) = (base.join("copy"), base.join("source"));
    fs::create_dir_all(copy.join("ro")).unwrap();
    fs::write(copy.join("ro/kept.txt"), "kept\n").unwrap();
    read_only(&copy.join("ro/kept.txt"));
    read_only(&copy.join("ro"));
    fs::create_dir(&source).unwrap();
    let late = copy.join("late.txt");
    let written = late.clone();
    BEFORE_RESTORE_CLEAR.with(|step| {
        *step.borrow_mut() = Some(Box::new(move || fs::write(&written, "late\n").unwrap()));
    });
    let parent = tree(&base);
    let restored = restore(spot(&parent, "copy"), spot(&parent, "source")).map_err(|e| e.0);
    assert_eq!(
        restored,
        Err("home_move_partial".to_owned()),
        "an entry added to the copy after its check is kept"
    );
    assert!(late.is_file(), "the late entry was removed");
    assert!(
        !copy.join("ro/kept.txt").exists(),
        "the checked readonly entry is cleared from the copy"
    );
    assert_eq!(
        fs::read_to_string(source.join("ro/kept.txt")).unwrap(),
        "kept\n",
        "the readonly entry is back in the source"
    );
}

#[cfg(windows)]
#[test]
fn a_source_name_windows_refuses_is_refused_before_any_create() {
    use crazyagent_win_sandbox::private::{Kind, create_at};
    let (mut made, mut refused) = (Vec::new(), Vec::new());
    for name in ["aux", "x.", "x "] {
        let (temp, base) = base();
        fs::create_dir(base.join("src")).unwrap();
        let held = super::super::held::hold(&base.join("src")).unwrap();
        match create_at(&held.handle, OsStr::new(name), Kind::NotFolder) {
            Ok(_) => made.push((temp, base, name)),
            Err(error) => refused.push((name, error.raw_os_error())),
        }
    }
    assert!(
        refused.is_empty(),
        "every source name is made, refused: {refused:?}"
    );
    for (_temp, base, name) in made {
        let before = names(&base.join("src"));
        let parent = tree(&base);
        let moved = move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
            .map_err(|error| error.0);
        assert_eq!(
            moved,
            Err("home_copy_name_refused".to_owned()),
            "a source name Windows refuses is refused: {name:?}"
        );
        assert_eq!(
            names(&base),
            ["src"],
            "nothing is made beside the source: {name:?}"
        );
        assert_eq!(
            names(&base.join("src")),
            before,
            "the source is untouched: {name:?}"
        );
    }
}

#[cfg(windows)]
#[test]
#[should_panic(expected = "a refusal code is a home_ code")]
fn a_refusal_code_outside_home_is_refused_by_its_assert() {
    let _ = super::super::platform::refusal("x");
}

/// Moves `src` in a folder to `dst` by copy. Input: the folder's path. Output: the move's
/// refusal code, or Ok.
#[cfg(windows)]
fn move_src(base: &Path) -> Result<(), String> {
    let parent = tree(base);
    move_by_copy(spot(&parent, "src"), spot(&parent, "dst"), ADD_STAGING)
        .map(drop)
        .map_err(|error| error.0)
}

/// Runs a Windows command with its output nulled. Inputs: the program and its arguments.
/// Output: whether it succeeded.
#[cfg(windows)]
fn ran(program: &str, args: &[&OsStr]) -> bool {
    std::process::Command::new(program)
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[cfg(windows)]
#[test]
fn a_junction_inside_a_copied_folder_is_refused_link_point() {
    let (_temp, base) = base();
    fs::create_dir(base.join("outside")).unwrap();
    fs::write(base.join("outside/o.txt"), "o\n").unwrap();
    fs::create_dir(base.join("src")).unwrap();
    let (junction, outside) = (base.join("src/j"), base.join("outside"));
    let made = ran(
        "cmd",
        &[
            OsStr::new("/c"),
            OsStr::new("mklink"),
            OsStr::new("/J"),
            junction.as_os_str(),
            outside.as_os_str(),
        ],
    );
    assert!(made, "the junction is made");
    let before = names(&base.join("src"));
    assert_eq!(
        move_src(&base),
        Err("home_copy_link_point".to_owned()),
        "a junction inside a copied folder is refused"
    );
    assert_eq!(
        names(&base),
        ["outside", "src"],
        "nothing is made beside the source"
    );
    assert_eq!(names(&base.join("src")), before, "the source is untouched");
    assert_eq!(
        names(&outside),
        ["o.txt"],
        "the outside folder is untouched"
    );
}

#[cfg(windows)]
#[test]
fn a_file_with_a_named_stream_is_refused_named_stream() {
    let (_temp, base) = base();
    fs::create_dir(base.join("src")).unwrap();
    fs::write(base.join("src/f.txt"), "f\n").unwrap();
    fs::write(base.join("src/f.txt:extra"), "extra\n").unwrap();
    assert_eq!(
        move_src(&base),
        Err("home_copy_named_stream".to_owned()),
        "a file with a named stream is refused"
    );
    assert_eq!(names(&base), ["src"], "nothing is made beside the source");
    assert_eq!(
        names(&base.join("src")),
        ["f.txt"],
        "the source is untouched"
    );
    assert_eq!(
        fs::read_to_string(base.join("src/f.txt:extra")).unwrap(),
        "extra\n",
        "the source keeps its named stream"
    );
}

#[cfg(windows)]
#[test]
fn a_folder_with_a_named_stream_is_refused_named_stream() {
    let (_temp, base) = base();
    fs::create_dir_all(base.join("src/sub")).unwrap();
    let written = fs::write(base.join("src/sub:extra"), "extra\n").is_ok();
    let read = fs::read_to_string(base.join("src/sub:extra")).ok();
    assert_eq!(
        (written, read.as_deref()),
        (true, Some("extra\n")),
        "the folder holds its named stream"
    );
    assert_eq!(
        move_src(&base),
        Err("home_copy_named_stream".to_owned()),
        "a folder with a named stream is refused"
    );
    assert_eq!(names(&base), ["src"], "nothing is made beside the source");
    assert_eq!(names(&base.join("src")), ["sub"], "the source is untouched");
}

#[cfg(windows)]
#[test]
fn an_encrypted_file_is_refused_encrypted() {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_ENCRYPTED: u32 = 0x4000;
    let (_temp, base) = base();
    fs::create_dir(base.join("src")).unwrap();
    let file = base.join("src/e.txt");
    fs::write(&file, "e\n").unwrap();
    let cipher = std::process::Command::new("cipher")
        .arg("/e")
        .arg(file.to_str().unwrap().trim_start_matches(r"\\?\"))
        .output()
        .unwrap();
    let attributes = fs::metadata(&file).unwrap().file_attributes();
    assert!(
        cipher.status.success() && attributes & FILE_ATTRIBUTE_ENCRYPTED != 0,
        "the file is encrypted: cipher exit {:?}, attributes {attributes:#x}, out {:?}, err {:?}",
        cipher.status.code(),
        String::from_utf8_lossy(&cipher.stdout),
        String::from_utf8_lossy(&cipher.stderr)
    );
    assert_eq!(
        move_src(&base),
        Err("home_copy_encrypted".to_owned()),
        "an encrypted file is refused"
    );
    assert_eq!(names(&base), ["src"], "nothing is made beside the source");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "e\n",
        "the source is untouched"
    );
}

#[cfg(windows)]
#[test]
fn an_entry_listed_as_in_the_cloud_is_refused_before_any_open() {
    let (_temp, base) = base();
    fs::create_dir(base.join("src")).unwrap();
    fs::write(base.join("src/c.txt"), "c\n").unwrap();
    cloud_fake::in_cloud("c.txt");
    assert_eq!(
        move_src(&base),
        Err("home_cloud_not_downloaded".to_owned()),
        "an entry listed as in the cloud is refused"
    );
    assert_eq!(cloud_fake::opens(), 0, "nothing opened the cloud entry");
    assert_eq!(names(&base), ["src"], "nothing is made beside the source");
    assert_eq!(
        fs::read_to_string(base.join("src/c.txt")).unwrap(),
        "c\n",
        "the source is untouched"
    );
}

#[cfg(windows)]
mod windows;
