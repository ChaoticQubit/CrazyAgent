use super::*;
use crate::migrations::{CHECKED, DATABASE, PROBE, check_copy, fill, private_create};
use crate::restore::recovery::{keep_live, usable};
use crate::restore::tests::{idle, no_texts, read, replaced, upgraded};
use crate::restore::{Hooks, RESTORE_FAILED, read_restore_record, restore_pinned_with};
use rusqlite::Connection;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The user extended attribute a row puts on the live file.
const ROW_XATTR: &str = "com.crazyagent.row";

/// The attributes a kept copy is compared on.
#[derive(Debug, PartialEq, Eq)]
struct Attributes {
    xattrs: Xattrs,
    mode: u32,
    uid: u32,
    acl: Vec<String>,
}

/// Hooks that never refuse and never sweep. Output: the hooks.
fn quiet_hooks() -> Hooks<'static> {
    Hooks {
        texts: &no_texts,
        busy: &idle,
        after_restore: &|_, _, _| {},
    }
}

/// The extended attribute names of an open file. Input: the file. Output: the names.
fn xattr_names(file: &File) -> BTreeSet<Vec<u8>> {
    let size = rustix::fs::flistxattr(file, &mut [0_u8; 0][..]).unwrap();
    let mut list = vec![0_u8; size];
    let got = rustix::fs::flistxattr(file, &mut list[..]).unwrap();
    assert_eq!(got, size);
    list.split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(<[u8]>::to_vec)
        .collect()
}

/// The ACL entry lines `/bin/ls -le` prints for a file. Input: the path. Output: the lines.
fn acl_lines(path: &Path) -> Vec<String> {
    let listed = std::process::Command::new("/bin/ls")
        .arg("-led")
        .arg(path)
        .output()
        .unwrap();
    assert!(listed.status.success());
    String::from_utf8(listed.stdout)
        .unwrap()
        .lines()
        .skip(1)
        .map(str::to_owned)
        .collect()
}

/// The attributes of a file a kept copy is compared on. Input: the path. Output: them.
fn attributes(path: &Path) -> Attributes {
    let file = File::open(path).unwrap();
    let metadata = file.metadata().unwrap();
    Attributes {
        xattrs: xattrs(&file).unwrap(),
        mode: metadata.mode(),
        uid: metadata.uid(),
        acl: acl_lines(path),
    }
}

/// Makes a file looser than a kept copy may be: mode 0644, one ACL entry and one user
/// extended attribute. Input: the path. Output: none.
fn loosen(path: &Path) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let file = File::open(path).unwrap();
    rustix::fs::fsetxattr(&file, ROW_XATTR, b"row", rustix::fs::XattrFlags::empty()).unwrap();
    let added = std::process::Command::new("/bin/chmod")
        .arg("+a")
        .arg("everyone allow read")
        .arg(path)
        .status()
        .unwrap();
    assert!(added.success());
    assert_eq!(acl_lines(path).len(), 1);
}

/// The files of a kept copy's folder with their sizes. Input: the folder. Output: them,
/// sorted by name.
fn listing(folder: &Path) -> Vec<(String, u64)> {
    let mut found: Vec<(String, u64)> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            (name, entry.metadata().unwrap().len())
        })
        .collect();
    found.sort();
    found
}

/// The two journal mode bytes of a SQLite file header. Input: the path. Output: them.
fn header_modes(path: &Path) -> (u8, u8) {
    let bytes = std::fs::read(path).unwrap();
    (bytes[18], bytes[19])
}

/// A clone step that refuses as a volume with no clones does. Output: the error.
fn no_clones(_: &File, _: &File, _: &str) -> std::io::Result<()> {
    Err(std::io::Error::from_raw_os_error(
        rustix::io::Errno::NOTSUP.raw_os_error(),
    ))
}

/// An upgraded engine root whose engine.db is in WAL mode with its last change still in
/// the WAL, left by a connection that does not checkpoint on close: `kept` reads ["wal"].
/// Output: the root and the database path.
fn upgraded_with_frames() -> (tempfile::TempDir, PathBuf) {
    let (root, path) = upgraded(true);
    let db = Connection::open(&path).unwrap();
    let mode: String = db
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    db.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .unwrap();
    db.execute_batch("PRAGMA wal_autocheckpoint = 0; UPDATE kept SET value = 'wal';")
        .unwrap();
    drop(db);
    let wal = std::fs::metadata(root.path().join("engine.db-wal")).unwrap();
    assert!(wal.len() > 0, "the change stays in the WAL");
    (root, path)
}

/// The kept copy's name a restore made. Input: its folder. Output: the name.
fn name(folder: &Path) -> String {
    folder.file_name().unwrap().to_str().unwrap().to_owned()
}

#[test]
fn a_kept_copy_holds_the_changes_still_in_the_wal() {
    let (_root, path) = upgraded_with_frames();

    let restored = restore_pinned_with(
        &path,
        &quiet_hooks(),
        SystemTime::now(),
        check_copy,
        &real(),
    )
    .unwrap();

    assert_eq!(
        read(&restored.kept.join(DATABASE)),
        (vec!["wal".to_owned()], 12)
    );
    assert_eq!(read(&path), (vec!["one".to_owned()], 11));
}

#[test]
fn a_kept_clone_has_the_header_and_files_of_a_kept_backup() {
    let (backup_root, backup_path) = upgraded_with_frames();
    let (clone_root, clone_path) = upgraded_with_frames();
    let clones = Cell::new(0);
    let counted = Seam {
        clone: &|src, dir, name| {
            clones.set(clones.get() + 1);
            clone_at(src, dir, name)
        },
        ..real()
    };
    let fallback = Seam {
        clone: &no_clones,
        ..real()
    };

    let by_backup = restore_pinned_with(
        &backup_path,
        &quiet_hooks(),
        SystemTime::now(),
        check_copy,
        &fallback,
    )
    .unwrap();
    let by_clone = restore_pinned_with(
        &clone_path,
        &quiet_hooks(),
        SystemTime::now(),
        check_copy,
        &counted,
    )
    .unwrap();

    assert_eq!(clones.get(), 1, "the clone path was taken");
    assert_eq!(
        header_modes(&by_clone.kept.join(DATABASE)),
        header_modes(&by_backup.kept.join(DATABASE))
    );
    assert_eq!(listing(&by_clone.kept), listing(&by_backup.kept));
    usable(backup_root.path(), &name(&by_backup.kept)).unwrap();
    usable(clone_root.path(), &name(&by_clone.kept)).unwrap();
}

#[test]
fn a_clone_after_the_strip_equals_a_fresh_private_file_in_its_folder() {
    let root = tempfile::tempdir_in(std::fs::canonicalize("/tmp").unwrap()).unwrap();
    let live_path = root.path().join("live.db");
    std::fs::write(&live_path, b"live bytes").unwrap();
    loosen(&live_path);
    let folder = root.path().join("kept");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&folder)
        .unwrap();
    let fresh = folder.join("fresh");
    drop(private_create(&fresh).unwrap());
    let live = File::open(&live_path).unwrap();
    let dir = File::open(&folder).unwrap();
    let baseline = fresh_xattrs(&dir).unwrap();
    eprintln!(
        "fresh-create xattr names: {:?}",
        baseline
            .keys()
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        baseline.keys().cloned().collect::<BTreeSet<_>>(),
        xattr_names(&File::open(&fresh).unwrap())
    );
    assert!(!folder.join(PROBE).exists());

    let kept = clone_kept(&live, &dir, DATABASE, &baseline, &real(), plain_sync).unwrap();

    assert_eq!(kept, Kept::Cloned);
    assert_eq!(attributes(&folder.join(DATABASE)), attributes(&fresh));
    assert_eq!(std::fs::read(folder.join(DATABASE)).unwrap(), b"live bytes");
}

#[test]
fn a_kept_backup_has_the_attributes_of_a_fresh_private_file_in_its_folder() {
    let root = tempfile::tempdir_in(std::fs::canonicalize("/tmp").unwrap()).unwrap();
    let live_path = root.path().join(DATABASE);
    let db = Connection::open(&live_path).unwrap();
    db.execute_batch("CREATE TABLE kept (value TEXT); INSERT INTO kept VALUES ('one');")
        .unwrap();
    loosen(&live_path);
    let folder = root.path().join("kept");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&folder)
        .unwrap();

    fill(&db, &folder, &no_texts).unwrap();

    let fresh = folder.join("fresh");
    drop(private_create(&fresh).unwrap());
    assert_eq!(attributes(&folder.join(DATABASE)), attributes(&fresh));
}

#[test]
fn a_restore_keeps_a_loose_live_file_by_a_clone_equal_to_its_fresh_marker() {
    let (root, path) = upgraded(true);
    loosen(&path);
    let clones = Cell::new(0);
    let counted = Seam {
        clone: &|src, dir, name| {
            clones.set(clones.get() + 1);
            clone_at(src, dir, name)
        },
        ..real()
    };

    let restored = restore_pinned_with(
        &path,
        &quiet_hooks(),
        SystemTime::now(),
        check_copy,
        &counted,
    )
    .unwrap();

    assert_eq!(clones.get(), 1, "the clone path was taken");
    assert_eq!(
        attributes(&restored.kept.join(DATABASE)),
        attributes(&restored.kept.join(CHECKED))
    );
    usable(root.path(), &name(&restored.kept)).unwrap();
}

#[test]
fn a_clone_left_with_an_attribute_is_unlinked_and_the_copy_is_kept_by_backup() {
    let (today_root, today_path) = upgraded(true);
    let (root, path) = upgraded(true);
    loosen(&path);
    let strips = Cell::new(0);
    let left = Seam {
        after_strip: &|clone| {
            strips.set(strips.get() + 1);
            rustix::fs::fsetxattr(clone, ROW_XATTR, b"left", rustix::fs::XattrFlags::empty())
                .unwrap();
        },
        ..real()
    };
    let fallback = Seam {
        clone: &no_clones,
        ..real()
    };
    let today = restore_pinned_with(
        &today_path,
        &quiet_hooks(),
        SystemTime::now(),
        check_copy,
        &fallback,
    )
    .unwrap();

    let restored =
        restore_pinned_with(&path, &quiet_hooks(), SystemTime::now(), check_copy, &left).unwrap();

    assert_eq!(strips.get(), 1, "the clone was made and stripped");
    let kept = restored.kept.join(DATABASE);
    assert_eq!(attributes(&kept), attributes(&restored.kept.join(CHECKED)));
    assert_eq!(attributes(&kept).mode, 0o100600);
    assert_eq!(listing(&restored.kept), listing(&today.kept));
    usable(root.path(), &name(&restored.kept)).unwrap();
    usable(today_root.path(), &name(&today.kept)).unwrap();
}

#[test]
fn a_mismatched_clone_whose_name_was_swapped_is_refused_and_the_other_file_stays() {
    let root = tempfile::tempdir_in(std::fs::canonicalize("/tmp").unwrap()).unwrap();
    let live_path = root.path().join("live.db");
    std::fs::write(&live_path, b"live bytes").unwrap();
    let folder = root.path().join("kept");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&folder)
        .unwrap();
    let swaps = Cell::new(0);
    let swapped = Seam {
        after_strip: &|clone| {
            rustix::fs::fsetxattr(clone, ROW_XATTR, b"left", rustix::fs::XattrFlags::empty())
                .unwrap();
        },
        before_unlink: &|dir, name| {
            swaps.set(swaps.get() + 1);
            rustix::fs::unlinkat(dir, name, rustix::fs::AtFlags::empty()).unwrap();
            let other = rustix::fs::openat(
                dir,
                name,
                rustix::fs::OFlags::WRONLY | rustix::fs::OFlags::CREATE | rustix::fs::OFlags::EXCL,
                rustix::fs::Mode::from_raw_mode(0o600),
            )
            .unwrap();
            rustix::io::write(&other, b"other").unwrap();
        },
        ..real()
    };
    let live = File::open(&live_path).unwrap();
    let dir = File::open(&folder).unwrap();

    let refused =
        clone_kept(&live, &dir, DATABASE, &Xattrs::new(), &swapped, plain_sync).unwrap_err();

    assert_eq!(swaps.get(), 1);
    assert!(refused.0.starts_with(RESTORE_FAILED), "{}", refused.0);
    assert_eq!(std::fs::read(folder.join(DATABASE)).unwrap(), b"other");
}

#[test]
fn a_restore_whose_clone_name_was_swapped_is_refused_before_any_write() {
    let (root, path) = upgraded(true);
    let before = std::fs::read(&path).unwrap();
    let swaps = Cell::new(0);
    let swapped = Seam {
        after_strip: &|clone| {
            rustix::fs::fsetxattr(clone, ROW_XATTR, b"left", rustix::fs::XattrFlags::empty())
                .unwrap();
        },
        before_unlink: &|dir, name| {
            swaps.set(swaps.get() + 1);
            rustix::fs::unlinkat(dir, name, rustix::fs::AtFlags::empty()).unwrap();
            drop(
                rustix::fs::openat(
                    dir,
                    name,
                    rustix::fs::OFlags::WRONLY
                        | rustix::fs::OFlags::CREATE
                        | rustix::fs::OFlags::EXCL,
                    rustix::fs::Mode::from_raw_mode(0o600),
                )
                .unwrap(),
            );
        },
        ..real()
    };

    let refused = restore_pinned_with(
        &path,
        &quiet_hooks(),
        SystemTime::now(),
        check_copy,
        &swapped,
    )
    .unwrap_err();

    assert_eq!(swaps.get(), 1);
    assert!(refused.0.starts_with(RESTORE_FAILED), "{}", refused.0);
    assert!(replaced(root.path()).is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(read_restore_record(root.path()), None);
}

#[test]
fn a_volume_with_no_clones_keeps_the_copy_by_backup() {
    let (root, path) = upgraded(true);
    let tries = Cell::new(0);
    let refusing = Seam {
        clone: &|src, dir, name| {
            tries.set(tries.get() + 1);
            no_clones(src, dir, name)
        },
        ..real()
    };

    let restored = restore_pinned_with(
        &path,
        &quiet_hooks(),
        SystemTime::now(),
        check_copy,
        &refusing,
    )
    .unwrap();

    assert_eq!(tries.get(), 1, "the clone was tried");
    assert_eq!(attributes(&restored.kept.join(DATABASE)).mode, 0o100600);
    usable(root.path(), &name(&restored.kept)).unwrap();
    assert_eq!(read(&path), (vec!["one".to_owned()], 11));
}

#[test]
fn engine_db_stays_held_alone_after_its_copy_is_kept() {
    let (_root, path) = upgraded(true);
    let refused = Cell::new(None);
    let hooks = Hooks {
        texts: &no_texts,
        busy: &idle,
        after_restore: &|_, _, _| {
            let other = Connection::open(&path).unwrap();
            other.busy_timeout(std::time::Duration::ZERO).unwrap();
            let read = other.query_row("SELECT count(*) FROM kept", [], |row| row.get::<_, i64>(0));
            refused.set(Some(read.is_err()));
        },
    };

    restore_pinned_with(&path, &hooks, SystemTime::now(), check_copy, &real()).unwrap();

    assert_eq!(refused.get(), Some(true), "a second connection was refused");
    assert_eq!(read(&path), (vec!["one".to_owned()], 11));
}

#[test]
fn a_clone_whose_kept_attribute_value_differs_from_a_fresh_file_is_unlinked() {
    let root = tempfile::tempdir_in(std::fs::canonicalize("/tmp").unwrap()).unwrap();
    let live_path = root.path().join("live.db");
    std::fs::write(&live_path, b"live bytes").unwrap();
    let live = File::open(&live_path).unwrap();
    rustix::fs::fsetxattr(&live, ROW_XATTR, b"source", rustix::fs::XattrFlags::empty()).unwrap();
    let folder = root.path().join("kept");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&folder)
        .unwrap();
    let dir = File::open(&folder).unwrap();
    let mut baseline = fresh_xattrs(&dir).unwrap();
    baseline.insert(ROW_XATTR.as_bytes().to_vec(), b"ours".to_vec());

    let kept = clone_kept(&live, &dir, DATABASE, &baseline, &real(), plain_sync).unwrap();

    assert_eq!(kept, Kept::Fallback);
    assert!(!folder.join(DATABASE).exists(), "the clone was unlinked");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
}

#[test]
fn a_kept_copy_leaves_no_probe_file_in_its_folder() {
    let (_root, path) = upgraded(true);

    let restored = restore_pinned_with(
        &path,
        &quiet_hooks(),
        SystemTime::now(),
        check_copy,
        &real(),
    )
    .unwrap();

    assert!(!restored.kept.join(PROBE).exists());
    assert!(
        listing(&restored.kept)
            .iter()
            .all(|(name, _)| name != PROBE)
    );
}

#[test]
fn a_put_back_keeps_a_loose_live_file_by_a_clone_equal_to_a_fresh_private_file() {
    let (root, path) = upgraded(true);
    loosen(&path);
    let before = std::fs::read(&path).unwrap();
    let clones = Cell::new(0);
    let counted = Seam {
        clone: &|src, dir, name| {
            clones.set(clones.get() + 1);
            clone_at(src, dir, name)
        },
        ..real()
    };
    let live = File::open(&path).unwrap();

    let saved = keep_live(&live, root.path(), SystemTime::now(), &counted).unwrap();

    assert_eq!(clones.get(), 1, "the clone path was taken");
    assert_eq!(
        listing(&saved),
        vec![(DATABASE.to_owned(), before.len() as u64)]
    );
    let fresh = saved.join("fresh");
    drop(private_create(&fresh).unwrap());
    assert_eq!(attributes(&saved.join(DATABASE)), attributes(&fresh));
    assert_eq!(std::fs::read(saved.join(DATABASE)).unwrap(), before);
}

#[test]
fn a_put_back_clone_left_with_an_attribute_is_unlinked_and_the_bytes_are_kept_by_reading() {
    let (root, path) = upgraded(true);
    loosen(&path);
    let before = std::fs::read(&path).unwrap();
    let strips = Cell::new(0);
    let left = Seam {
        after_strip: &|clone| {
            strips.set(strips.get() + 1);
            rustix::fs::fsetxattr(clone, ROW_XATTR, b"left", rustix::fs::XattrFlags::empty())
                .unwrap();
        },
        ..real()
    };
    let live = File::open(&path).unwrap();

    let saved = keep_live(&live, root.path(), SystemTime::now(), &left).unwrap();

    assert_eq!(strips.get(), 1, "the clone was made and stripped");
    assert_eq!(
        listing(&saved),
        vec![(DATABASE.to_owned(), before.len() as u64)]
    );
    let fresh = saved.join("fresh");
    drop(private_create(&fresh).unwrap());
    assert_eq!(attributes(&saved.join(DATABASE)), attributes(&fresh));
    assert_eq!(std::fs::read(saved.join(DATABASE)).unwrap(), before);
}

#[test]
fn a_put_back_whose_clone_name_was_swapped_is_refused_and_keeps_no_folder() {
    let (root, path) = upgraded(true);
    let before = std::fs::read(&path).unwrap();
    let swaps = Cell::new(0);
    let swapped = Seam {
        after_strip: &|clone| {
            rustix::fs::fsetxattr(clone, ROW_XATTR, b"left", rustix::fs::XattrFlags::empty())
                .unwrap();
        },
        before_unlink: &|dir, name| {
            swaps.set(swaps.get() + 1);
            rustix::fs::unlinkat(dir, name, rustix::fs::AtFlags::empty()).unwrap();
            drop(
                rustix::fs::openat(
                    dir,
                    name,
                    rustix::fs::OFlags::WRONLY
                        | rustix::fs::OFlags::CREATE
                        | rustix::fs::OFlags::EXCL,
                    rustix::fs::Mode::from_raw_mode(0o600),
                )
                .unwrap(),
            );
        },
        ..real()
    };
    let live = File::open(&path).unwrap();

    let refused = keep_live(&live, root.path(), SystemTime::now(), &swapped).unwrap_err();

    assert_eq!(swaps.get(), 1);
    assert!(refused.0.starts_with(RESTORE_FAILED), "{}", refused.0);
    assert!(replaced(root.path()).is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), before);
}
