use super::packet::{owner_packet, owner_packet_copy};
use super::{Admitted, KEYS, KeyRoot, OwnerError, OwnerKeys, Published, read_capability};
use kernel_sandbox::profile::consts::ENGINE_SECRET_FILES;

/// The capability names in the kernel engine secret list are exactly the host's owner keys,
/// in order, so every profile built on that list, the engine's and the host's, denies each
/// owner capability file by name.
#[test]
fn the_engine_secret_cap_names_equal_the_host_keys() {
    let named: Vec<&str> = ENGINE_SECRET_FILES
        .iter()
        .copied()
        .filter(|name| name.ends_with(".cap"))
        .collect();
    assert_eq!(named, KEYS, "the engine secret cap names");
}

/// The host's endpoint file name is in the kernel engine secret list, so every profile built
/// on it denies a sandboxed agent the host's socket by name.
#[test]
fn the_engine_secret_files_name_the_hosts_endpoint() {
    assert!(
        ENGINE_SECRET_FILES.contains(&crate::daemon::ENDPOINT_NAME),
        "the engine secret files"
    );
}

/// A stand-in admission of one owner: only its epoch changes between registrations.
#[derive(Clone, Debug, PartialEq)]
struct Owner {
    epoch: i64,
}

impl Admitted for Owner {
    fn same_owner(&self, _other: &Self) -> bool {
        true
    }

    fn epoch(&self) -> i64 {
        self.epoch
    }
}

/// The stand-in owner at an epoch. Input: the epoch. Output: the admission.
fn owner(epoch: i64) -> Owner {
    Owner { epoch }
}

/// A private owner generation folder in a fresh temp folder, opened as the engine opens one.
/// Output: the temp folder, kept alive by the caller, and the held root.
#[cfg(unix)]
fn key_root() -> (tempfile::TempDir, KeyRoot) {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let path = std::fs::canonicalize(temp.path())
        .unwrap()
        .join("o0123abcd");
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = KeyRoot::open(&path).unwrap();
    (temp, root)
}

/// A private owner generation folder in a fresh temp folder spelled as Windows names it,
/// opened as the engine opens one. Output: the temp folder, kept alive by the caller, and
/// the held root.
#[cfg(windows)]
fn key_root() -> (tempfile::TempDir, KeyRoot) {
    let temp = tempfile::tempdir().unwrap();
    let full = std::fs::canonicalize(temp.path()).unwrap();
    let base = std::path::PathBuf::from(full.to_str().unwrap().strip_prefix(r"\\?\").unwrap());
    let path = base.join("o0123abcd");
    drop(crazyagent_win_sandbox::private::dir(&path).unwrap());
    let root = KeyRoot::open(&path).unwrap();
    (temp, root)
}

/// Both owner slots made in a root, each active at epoch 1 with a fresh capability file.
/// Input: the root. Output: the keys.
fn made(root: &KeyRoot) -> OwnerKeys<Owner> {
    let mut created = Vec::new();
    let keys = OwnerKeys::create(root, [(true, owner(1)), (true, owner(1))], &mut created).unwrap();
    assert_eq!(created.len(), KEYS.len());
    keys
}

/// The packet a client of one slot sends, built from the capability file it reads. Inputs:
/// the root and the slot. Output: the packet.
fn packet(root: &KeyRoot, slot: usize) -> super::packet::OwnerPacket {
    let read = read_capability(root, slot).unwrap();
    owner_packet(b"CAO1", u8::try_from(slot).unwrap(), &read)
}

/// The socket check of a host whose socket is the one it bound. Output: unchanged.
fn unchanged() -> Result<bool, OwnerError> {
    Ok(true)
}

/// The refusal code of a result that must be refused. Input: the result. Output: the code.
fn refusal<T>(result: Result<T, OwnerError>) -> String {
    match result {
        Err(error) => error.0,
        Ok(_) => panic!("expected a refusal"),
    }
}

/// One slot's registration as the keys hold it. Inputs: the keys and the slot. Output:
/// whether it is active, and its admission.
fn registered(keys: &OwnerKeys<Owner>, slot: usize) -> (bool, Owner) {
    keys.registrations().unwrap()[slot].clone()
}

/// A packet whose capability differs from the held one in its first byte or in its last is
/// refused through the constant-time compare with the one failure code, and the right packet
/// is admitted as its slot's owner.
#[test]
fn a_bad_token_is_refused_in_constant_time() {
    let (_temp, root) = key_root();
    let keys = made(&root);
    let good = packet(&root, 0);
    assert_eq!(keys.authenticate(&good, unchanged).unwrap(), owner(1));
    for at in [5, super::packet::OWNER_PACKET_BYTES - 1] {
        let mut bad = owner_packet_copy(&good);
        bad[at] ^= 1;
        assert_eq!(
            refusal(keys.authenticate(&bad, unchanged)),
            "owner_authentication_failed",
            "byte {at}"
        );
    }
}

/// A capability file whose bytes change in place, the same file, owner, mode and one link,
/// refuses the owner whose packet carries the capability the host made.
#[cfg(unix)]
#[test]
fn a_changed_key_file_refuses_the_owner() {
    use std::os::unix::fs::FileExt;
    let (_temp, root) = key_root();
    let keys = made(&root);
    let held = packet(&root, 1);
    assert_eq!(keys.authenticate(&held, unchanged).unwrap(), owner(1));
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(root.path().join(KEYS[1]))
        .unwrap();
    file.write_all_at(&[7; 32], 0).unwrap();
    assert_eq!(
        refusal(keys.authenticate(&held, unchanged)),
        "owner_capability_content_changed"
    );
}

/// An owner slot holds its capability behind a pointer, so moving the keys or a slot copies
/// only the pointer and leaves no copy of the capability behind.
#[test]
fn an_owner_slot_token_is_held_behind_a_pointer() {
    assert_eq!(OwnerKeys::<Owner>::token_size(), size_of::<usize>());
}

/// A late publication of an older epoch never replaces a newer registration, one of the same
/// epoch never reopens a slot closed at it, and one from a control sent before the slot's
/// last close is adopted closed; only a control sent after the close opens the slot again.
#[test]
fn a_late_publication_never_replaces_a_newer_registration_or_reopens_a_closed_one() {
    let (_temp, root) = key_root();
    let keys = made(&root);
    assert!(matches!(
        keys.publish(0, false, owner(2), 1),
        Ok(Published::Changed { .. })
    ));
    assert!(
        matches!(keys.publish(0, true, owner(1), 2), Ok(Published::Unchanged)),
        "an older late settle does not replace the newer registration"
    );
    assert_eq!(registered(&keys, 0), (false, owner(2)));
    assert!(
        matches!(keys.publish(0, true, owner(2), 3), Ok(Published::Unchanged)),
        "a settle of the same epoch never reopens a closed slot"
    );
    assert_eq!(registered(&keys, 0), (false, owner(2)));
    assert_eq!(keys.close(0, 5).unwrap(), owner(2));
    assert!(matches!(
        keys.publish(0, true, owner(3), 4),
        Ok(Published::Changed { .. })
    ));
    assert_eq!(registered(&keys, 0), (false, owner(3)));
    assert_eq!(
        refusal(keys.authenticate(&packet(&root, 0), unchanged)),
        "owner_authentication_failed"
    );
    assert!(matches!(
        keys.publish(0, true, owner(4), 6),
        Ok(Published::Changed { .. })
    ));
    assert_eq!(registered(&keys, 0), (true, owner(4)));
    assert_eq!(
        keys.authenticate(&packet(&root, 0), unchanged).unwrap(),
        owner(4)
    );
}

/// A capability file that gained a second hard link is not the file the host made, so
/// cleanup keeps it and its link in place.
#[cfg(unix)]
#[test]
fn cleanup_preserves_hardlinked_capability() {
    use super::Identity;
    use std::os::unix::fs::{FileExt, PermissionsExt};
    let directory = tempfile::tempdir_in(std::fs::canonicalize("/tmp").unwrap()).unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = KeyRoot::open(directory.path()).unwrap();
    let file = root.open_key(KEYS[0], true).unwrap();
    file.write_all_at(&[1; 32], 0).unwrap();
    let identity = Identity::of(&file.metadata().unwrap());
    std::fs::hard_link(
        directory.path().join(KEYS[0]),
        directory.path().join("extra"),
    )
    .unwrap();
    assert_eq!(
        root.unlink_owned(KEYS[0], identity, false, None)
            .unwrap_err()
            .0,
        "owner_cleanup_replaced_artifact_preserved"
    );
    assert!(directory.path().join(KEYS[0]).exists());
    assert!(directory.path().join("extra").exists());
}

#[test]
fn a_packet_with_another_mark_or_slot_is_refused() {
    let (_temp, root) = key_root();
    let keys = made(&root);
    for slot in 0..2 {
        let good = packet(&root, slot);
        assert!(keys.authenticate(&good, unchanged).is_ok(), "slot {slot}");
        for (at, value) in [(0, b'c'), (1, b'a'), (2, b'o'), (3, b'2'), (4, 2), (4, 255)] {
            let mut bad = owner_packet_copy(&good);
            bad[at] = value;
            assert_eq!(
                refusal(keys.authenticate(&bad, unchanged)),
                "owner_authentication_failed",
                "byte {at} {value}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn cleanup_removes_both_capabilities_even_after_one_fails() {
    let (_temp, root) = key_root();
    let keys = made(&root);
    keys.cleanup().expect("both removed");
    for name in KEYS {
        assert!(!root.path().join(name).exists(), "{name}");
    }
    let (_temp, root) = key_root();
    let keys = made(&root);
    std::fs::hard_link(root.path().join(KEYS[0]), root.path().join("second")).unwrap();
    assert!(keys.cleanup().is_err());
    assert!(root.path().join(KEYS[0]).exists());
    assert!(!root.path().join(KEYS[1]).exists());
}
