use super::*;
use std::os::unix::fs::symlink;

fn refused(path: &Path) -> Option<&'static str> {
    open_owned(path).err()
}

#[test]
fn only_a_plain_file_of_the_hosts_user_is_opened_and_never_through_a_link() {
    let dir = tempfile::tempdir().expect("tempdir");
    let at = |name: &str| dir.path().join(name);
    fs::write(at("plain"), b"x").expect("a file");
    assert_eq!(refused(&at("plain")), None);
    symlink(at("plain"), at("link")).expect("a link");
    assert_eq!(refused(&at("link")), Some("process_import_unreadable"));
    assert_eq!(refused(&at("missing")), Some("process_import_unreadable"));
    assert_eq!(refused(dir.path()), Some("process_import_unsafe"));
    let made = std::process::Command::new("/usr/bin/mkfifo")
        .arg(at("pipe"))
        .status()
        .expect("mkfifo");
    assert!(made.success());
    assert_eq!(refused(&at("pipe")), Some("process_import_unsafe"));
    let others = Path::new("/usr/bin/true");
    assert_eq!(refused(others), Some("process_import_unsafe"));
}
