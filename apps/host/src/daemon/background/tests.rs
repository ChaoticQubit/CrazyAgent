use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

#[test]
fn a_detached_hosts_errors_are_appended_to_a_log_of_the_owners_alone() {
    let dir = tempfile::tempdir().expect("tempdir");
    let log = dir.path().join(LOG_NAME);
    let kept = rustix::io::dup(rustix::stdio::stderr()).expect("kept");
    let say = |text: &[u8]| rustix::io::write(rustix::stdio::stderr(), text).expect("said");
    detach(dir.path()).expect("detached");
    say(b"one ");
    detach(dir.path()).expect("again");
    say(b"two");
    rustix::stdio::dup2_stderr(&kept).expect("back");
    assert_eq!(std::fs::read(&log).expect("read"), b"one two");
    let mode = std::fs::metadata(&log).expect("made").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    std::fs::remove_file(&log).expect("gone");
    symlink(dir.path().join("other"), &log).expect("a link");
    assert!(detach(dir.path()).is_err());
    assert!(!dir.path().join("other").exists());
    assert!(detach(&dir.path().join("no")).is_err());
}
