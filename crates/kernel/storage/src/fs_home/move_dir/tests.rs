use super::{MoveRefusal, move_into};
use std::path::{Path, PathBuf};

/// A canonical projects home and a project folder beside it holding one marker file, in a
/// fresh temp folder. Output: the guard, the home and the project folder.
fn layout() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    let home = root.join("home");
    let source = root.join("work").join("app");
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("marker"), "kept").unwrap();
    (temp, home, source)
}

/// Whether the project folder is still whole where it was. Input: the folder. Output: the
/// answer.
fn untouched(source: &Path) -> bool {
    std::fs::read_to_string(source.join("marker")).is_ok_and(|text| text == "kept")
}

#[test]
fn a_name_that_is_not_one_plain_part_is_refused_and_nothing_moves() {
    let (_temp, home, source) = layout();
    for name in ["a/b", "a\\b", "..", ".x", ""] {
        assert_eq!(
            move_into(&home, &source, name),
            Err(MoveRefusal::Scope),
            "{name:?}"
        );
        assert!(untouched(&source), "{name:?}");
    }
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn a_project_folder_that_is_a_link_is_refused() {
    let (_temp, home, source) = layout();
    let linked = source.parent().unwrap().join("linked");
    std::os::unix::fs::symlink(&source, &linked).unwrap();
    assert_eq!(move_into(&home, &linked, "app"), Err(MoveRefusal::Link));
    assert!(std::fs::symlink_metadata(home.join("app")).is_err());
    assert!(untouched(&source));
}

#[test]
fn a_target_name_already_taken_is_refused_and_the_source_stays() {
    let (_temp, home, source) = layout();
    std::fs::create_dir(home.join("app")).unwrap();
    assert_eq!(move_into(&home, &source, "app"), Err(MoveRefusal::Exists));
    assert!(untouched(&source));
    assert_eq!(std::fs::read_dir(home.join("app")).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn a_dangling_link_at_the_target_is_refused_and_nothing_is_made_outside() {
    let (_temp, home, source) = layout();
    let outside = home.parent().unwrap().join("outside");
    std::os::unix::fs::symlink(&outside, home.join("app")).unwrap();
    assert_eq!(move_into(&home, &source, "app"), Err(MoveRefusal::Exists));
    assert!(std::fs::symlink_metadata(&outside).is_err());
    assert!(untouched(&source));
}

#[test]
fn a_folder_on_the_home_volume_is_renamed_into_the_home() {
    let (_temp, home, source) = layout();
    #[cfg(unix)]
    let before = std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&source).unwrap());
    assert_eq!(move_into(&home, &source, "app"), Ok(()));
    assert!(std::fs::symlink_metadata(&source).is_err());
    assert!(untouched(&home.join("app")));
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(home.join("app")).unwrap()),
        before
    );
}

#[cfg(windows)]
#[test]
fn a_project_folder_that_is_a_junction_is_refused() {
    let (_temp, home, source) = layout();
    let linked = source.parent().unwrap().join("linked");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&linked)
        .arg(&source)
        .status()
        .unwrap();
    assert!(made.success());
    assert_eq!(move_into(&home, &linked, "app"), Err(MoveRefusal::Link));
    assert!(std::fs::symlink_metadata(home.join("app")).is_err());
    assert!(untouched(&source));
}

#[cfg(windows)]
#[test]
fn a_name_windows_refuses_is_refused_before_any_open() {
    let (_temp, home, source) = layout();
    for name in ["a.", "a ", "CON", "a?b"] {
        assert_eq!(
            move_into(&home, &source, name),
            Err(MoveRefusal::Scope),
            "{name:?}"
        );
        assert!(untouched(&source), "{name:?}");
    }
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
}

#[cfg(windows)]
#[test]
#[ignore = "needs admin rights to give the folder to another account; hosted windows runs it"]
fn a_project_folder_another_account_owns_is_refused() {
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "this row gives a folder to another account, so it runs only on a hosted farm runner"
    );
    let (_temp, home, source) = layout();
    let set = std::process::Command::new("icacls")
        .arg(&source)
        .args(["/setowner", "*S-1-5-32-545"])
        .status()
        .unwrap();
    assert!(set.success());
    assert_eq!(move_into(&home, &source, "app"), Err(MoveRefusal::Owner));
    assert!(untouched(&source));
}

#[cfg(windows)]
#[test]
#[ignore = "needs admin rights to give the folder to another account; hosted windows runs it"]
fn a_home_another_account_owns_receives_no_project() {
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "this row gives a folder to another account, so it runs only on a hosted farm runner"
    );
    let (_temp, home, source) = layout();
    let set = std::process::Command::new("icacls")
        .arg(&home)
        .args(["/setowner", "*S-1-5-32-545"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(set.success());
    assert_eq!(move_into(&home, &source, "app"), Err(MoveRefusal::Owner));
    assert!(untouched(&source));
    assert!(!home.join("app").exists());
}

#[cfg(unix)]
#[test]
#[ignore = "needs passwordless sudo to give the folder to another user; farm ubuntu runs it"]
fn a_project_folder_another_user_owns_is_refused() {
    let (_temp, home, source) = layout();
    let set = std::process::Command::new("sudo")
        .args(["-n", "chown", "65534"])
        .arg(&source)
        .status()
        .unwrap();
    assert!(set.success());
    assert_eq!(move_into(&home, &source, "app"), Err(MoveRefusal::Owner));
    assert!(untouched(&source));
}

/// Gives a folder back to this user through `sudo -n chown` when dropped, so a row that gave
/// it to another user leaves nothing foreign in the runner's temp folder, on a panic too.
/// Holds the folder's path.
#[cfg(unix)]
struct GivenBack(PathBuf);

#[cfg(unix)]
impl Drop for GivenBack {
    fn drop(&mut self) {
        let _ = std::process::Command::new("sudo")
            .args(["-n", "chown"])
            .arg(rustix::process::getuid().as_raw().to_string())
            .arg(&self.0)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

#[cfg(unix)]
#[test]
#[ignore = "needs passwordless sudo to give the folder to another user; farm ubuntu runs it"]
fn a_home_another_user_owns_receives_no_project() {
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "this row gives a folder to another user through sudo, so it runs only on a hosted farm runner"
    );
    let (_temp, home, source) = layout();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o777)).unwrap();
    let set = std::process::Command::new("sudo")
        .args(["-n", "chown", "65534"])
        .arg(&home)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(set.success());
    let _back = GivenBack(home.clone());
    assert_eq!(move_into(&home, &source, "app"), Err(MoveRefusal::Owner));
    assert!(untouched(&source));
    assert!(std::fs::symlink_metadata(home.join("app")).is_err());
}

#[cfg(unix)]
fn swap_for_a_link(source: &Path) {
    let parent = source.parent().unwrap();
    std::fs::rename(source, parent.join("swapped-away")).unwrap();
    std::os::unix::fs::symlink(parent.join("outside"), source).unwrap();
}

#[cfg(unix)]
#[test]
fn a_folder_swapped_for_a_link_before_the_rename_is_put_back_and_refused() {
    let (_temp, home, source) = layout();
    let outside = source.parent().unwrap().join("outside");
    std::fs::create_dir(&outside).unwrap();
    super::BEFORE_RENAME.with(|hook| hook.set(Some(swap_for_a_link)));
    let moved = move_into(&home, &source, "app");
    super::BEFORE_RENAME.with(|hook| hook.set(None));
    assert_eq!(moved, Err(MoveRefusal::Link));
    assert!(std::fs::symlink_metadata(home.join("app")).is_err());
    assert!(
        std::fs::symlink_metadata(&source)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    assert!(untouched(&source.parent().unwrap().join("swapped-away")));
}

#[cfg(unix)]
#[test]
fn a_folder_whose_landing_cannot_be_read_back_is_put_back_and_refused() {
    let (_temp, home, source) = layout();
    super::VERIFY_FAILS.with(|cell| cell.set(true));
    let moved = move_into(&home, &source, "app");
    super::VERIFY_FAILS.with(|cell| cell.set(false));
    assert_eq!(moved, Err(MoveRefusal::Failed("verify")));
    assert!(untouched(&source), "the folder is back where it was");
    assert!(std::fs::symlink_metadata(home.join("app")).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_on_another_volume_is_refused_as_cross_volume() {
    use std::os::unix::fs::MetadataExt;
    let (_temp, home, _) = layout();
    let other = tempfile::tempdir_in("/dev/shm").unwrap();
    assert_ne!(
        std::fs::metadata(other.path()).unwrap().dev(),
        std::fs::metadata(&home).unwrap().dev()
    );
    let source = other.path().join("app");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("marker"), "kept").unwrap();
    assert_eq!(
        move_into(&home, &source, "app"),
        Err(MoveRefusal::CrossVolume)
    );
    assert!(untouched(&source));
    assert!(std::fs::symlink_metadata(home.join("app")).is_err());
}
