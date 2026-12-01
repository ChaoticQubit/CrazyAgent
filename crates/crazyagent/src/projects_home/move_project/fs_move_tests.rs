use super::super::move_tests::Case;
use super::super::{AddMode, Finished, Tally};
use std::time::Duration;

/// A project folder swapped for a link after the move was planned is never carried into
/// the home: the rename goes through the projects plugin and the kernel, which refuse a
/// link, so nothing lands at the target, the real folder is untouched and the stored root
/// stays the origin.
#[test]
fn a_project_folder_swapped_for_a_link_after_the_plan_is_never_moved() {
    let case = Case::new();
    let planned = case.plan(AddMode::Move, &[]).unwrap();
    let aside = case.repo.parent().unwrap().join("aside");
    std::fs::rename(&case.repo, &aside).unwrap();
    std::os::unix::fs::symlink(&aside, &case.repo).unwrap();
    let moved = planned.run_with(Duration::ZERO, &Tally::default());
    assert_eq!(moved.err().map(|e| e.0), Some("fs_link".to_owned()));
    assert!(std::fs::symlink_metadata(case.target()).is_err());
    assert!(aside.join("README").is_file());
    assert_eq!(case.finish(false), Some(Finished::Left));
    assert_eq!(case.stored_folder(), case.repo);
}

/// An engine that stopped after a swap moved the folder away and left a link at the
/// target settles the pending move with no repoint: a link at the target is not a landed
/// folder, so the stored root stays the origin.
#[test]
fn a_link_left_at_the_target_by_a_cut_short_move_is_not_taken_as_landed() {
    let case = Case::new();
    drop(case.plan(AddMode::Move, &[]).unwrap());
    let aside = case.repo.parent().unwrap().join("aside");
    std::fs::rename(&case.repo, &aside).unwrap();
    std::os::unix::fs::symlink(&aside, case.target()).unwrap();
    assert_eq!(case.finish(false), Some(Finished::Left));
    assert_eq!(case.stored_folder(), case.repo);
    assert!(
        std::fs::symlink_metadata(case.target())
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// A project on another volume than the home falls from the plugin's rename to the
/// checked copy under the same pending move, and ends in the home with its root moved.
#[cfg(target_os = "linux")]
#[test]
fn a_project_on_another_volume_is_moved_by_the_copy_path() {
    let shm = tempfile::tempdir_in("/dev/shm").unwrap();
    let case = Case::at(|_| shm.path().to_path_buf());
    assert!(matches!(
        case.move_project(AddMode::Move, &[]),
        Ok(Finished::Moved { .. })
    ));
    assert!(case.target().join("README").is_file());
    assert!(std::fs::symlink_metadata(&case.repo).is_err());
    assert_eq!(case.stored_folder(), case.target());
}
