#![cfg(unix)]

#[cfg(target_os = "macos")]
mod image_support;

use crazyagent::projects_home::{copy_tree, move_by_copy, plan_move, verify_tree};
use kernel_storage::fs_home::flush::before_each_for_test;
use std::cell::Cell;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// A temp folder with a projects home holding the folder `app`, a copy of that folder to
/// compare with, and a folder for engine data.
struct Case {
    _temp: tempfile::TempDir,
    home: PathBuf,
    kept: PathBuf,
    engine: PathBuf,
}

impl Case {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let case = Self {
            _temp: temp,
            home: root.join("home"),
            kept: root.join("kept"),
            engine: root.join("engine"),
        };
        fs::create_dir(&case.engine).unwrap();
        fs::create_dir_all(case.app().join("src")).unwrap();
        fs::write(case.app().join("README.md"), "hello\n").unwrap();
        fs::write(case.app().join("src/main.rs"), vec![7u8; 200_000]).unwrap();
        std::os::unix::fs::symlink("src/main.rs", case.app().join("main")).unwrap();
        copy_tree(&case.app(), &case.kept).unwrap();
        case
    }

    fn app(&self) -> PathBuf {
        self.home.join("app")
    }
}

/// A folder on another drive than the temp folder, gone when dropped.
struct Drive {
    folder: PathBuf,
    _temp: tempfile::TempDir,
    #[cfg(target_os = "macos")]
    _images: fs::File,
}

impl Drive {
    #[cfg(target_os = "linux")]
    fn new() -> Self {
        let temp = tempfile::tempdir_in("/dev/shm").unwrap();
        Self {
            folder: temp.path().canonicalize().unwrap(),
            _temp: temp,
        }
    }

    #[cfg(target_os = "macos")]
    fn new() -> Self {
        let images = image_support::lock();
        let temp = tempfile::tempdir().unwrap();
        let [disk, mount] = ["drive.dmg", "mount"].map(|name| temp.path().join(name));
        fs::create_dir(&mount).unwrap();
        assert!(hdiutil(
            &["create", "-size", "16m", "-fs", "APFS"],
            &[&disk]
        ));
        assert!(hdiutil(
            &["attach", "-nobrowse", "-mountpoint"],
            &[&mount, &disk]
        ));
        Self {
            folder: mount.canonicalize().unwrap(),
            _temp: temp,
            _images: images,
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for Drive {
    fn drop(&mut self) {
        hdiutil(&["detach", "-force"], &[&self.folder]);
    }
}

#[cfg(target_os = "macos")]
fn hdiutil(arguments: &[&str], paths: &[&Path]) -> bool {
    let mut command = std::process::Command::new("/usr/bin/hdiutil");
    let status = kernel_processes::spawn_gate::status(command.args(arguments).args(paths));
    status.is_ok_and(|status| status.success())
}

/// Fails this thread's next flushes. Input: how many.
fn fail_flushes(count: u32) {
    let mut left = count;
    before_each_for_test(move || match left {
        0 => Ok(()),
        _ => {
            left -= 1;
            Err(io::Error::other("the drive takes no flush"))
        }
    });
}

fn device(folder: &Path) -> u64 {
    fs::metadata(folder).unwrap().dev()
}

#[test]
fn a_folder_whose_copy_cannot_be_flushed_is_kept_whole() {
    let case = Case::new();
    let landed = case.engine.join("app");
    fail_flushes(1);
    let moved = move_by_copy(&case.app(), &landed);
    assert_eq!(moved.unwrap_err().0, "home_move_source_left");
    verify_tree(&case.kept, &case.app()).unwrap();
    verify_tree(&case.kept, &landed).unwrap();
}

#[test]
fn a_folder_is_cleared_only_after_its_placed_copy_is_flushed() {
    let case = Case::new();
    let landed = case.engine.join("app");
    let flushes = Rc::new(Cell::new(0));
    let (counted, kept, trees) = (
        flushes.clone(),
        case.kept.clone(),
        [case.app(), landed.clone()],
    );
    before_each_for_test(move || {
        for tree in &trees {
            verify_tree(&kept, tree).unwrap();
        }
        counted.set(counted.get() + 1);
        Ok(())
    });
    move_by_copy(&case.app(), &landed).unwrap();
    assert_eq!(flushes.get(), 1);
    assert!(fs::symlink_metadata(case.app()).is_err());
    verify_tree(&case.kept, &landed).unwrap();
}

#[test]
fn a_home_move_whose_flush_fails_keeps_the_old_home_whole() {
    let drive = Drive::new();
    for (failures, code, copied) in [
        (1, "home_move_failed", false),
        (2, "home_move_partial", true),
    ] {
        let case = Case::new();
        let next = drive.folder.join(code);
        fs::create_dir(&next).unwrap();
        assert_ne!(device(&case.home), device(&next));
        let plan = plan_move(&case.home, &next, &case.engine).unwrap();
        fail_flushes(failures);
        assert_eq!(plan.run().unwrap_err().0, code);
        verify_tree(&case.kept, &case.app()).unwrap();
        assert_eq!(next.join("app").exists(), copied, "{code}");
        if copied {
            verify_tree(&case.kept, &next.join("app")).unwrap();
        }
    }
}
