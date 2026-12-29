use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

#[test]
fn each_launch_gets_its_own_token_only_this_user_can_read() {
    let held = tempfile::tempdir().unwrap();
    let outside = held.path().join("outside");
    fs::write(&outside, "kept").unwrap();
    std::os::unix::fs::symlink(&outside, held.path().join(FILE)).unwrap();
    let (path, first) = issue(held.path()).unwrap();
    let (_, second) = issue(held.path()).unwrap();
    assert_ne!(first, second);
    assert_eq!(fs::read_to_string(&path).unwrap(), second);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read_to_string(outside).unwrap(), "kept");
    remove(held.path()).unwrap();
    remove(held.path()).unwrap();
    assert!(!path.exists());
}
