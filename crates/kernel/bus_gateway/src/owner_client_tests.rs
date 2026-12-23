use super::packet::owner_packet;
use super::{KEYS, open_root, read_capability};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

fn owner_folder(base: &Path) -> PathBuf {
    let folder = base.join("state");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&folder)
        .unwrap();
    folder
}

fn capability(folder: &Path, byte: u8) -> PathBuf {
    let file = folder.join(KEYS[1]);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)
        .unwrap()
        .write_all(&[byte; 32])
        .unwrap();
    file
}

#[test]
fn a_capability_file_reads_into_a_desktop_packet() {
    let base = tempfile::tempdir().unwrap();
    let folder = owner_folder(base.path());
    capability(&folder, 7);
    let token = read_capability(&open_root(&folder).unwrap(), 1).unwrap();
    let packet = owner_packet(b"CAO1", 1, &token);
    assert_eq!(&packet[..5], b"CAO1\x01");
    assert_eq!(&packet[5..], [7; 32]);
}

#[test]
fn a_shared_or_linked_capability_file_is_refused() {
    let base = tempfile::tempdir().unwrap();
    let folder = owner_folder(base.path());
    let file = capability(&folder, 7);
    let root = open_root(&folder).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read_capability(&root, 1).is_err(), "a shared file");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(read_capability(&root, 1).is_ok());
    std::fs::hard_link(&file, base.path().join("second")).unwrap();
    assert!(read_capability(&root, 1).is_err(), "a second name");
    std::fs::remove_file(&file).unwrap();
    std::fs::remove_file(base.path().join("second")).unwrap();
    let target = base.path().join("target");
    std::fs::write(&target, [7; 32]).unwrap();
    std::os::unix::fs::symlink(&target, &file).unwrap();
    assert!(read_capability(&root, 1).is_err(), "a link");
}
