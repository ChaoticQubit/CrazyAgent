use super::{Root, read_key, replace_key, store_key};
use crate::engine::owner::AccountSecret;
use crate::protocol::CredentialRef;
use crate::storage::accounts::ACCOUNT_KEYS;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const NAME: &str = "anthropic-key-0123456789abcdef0123";

/// A private owner root in a fresh 0700 temp folder, beside which the key folder goes.
/// Output: the temp folder, kept alive by the caller, its real path and the held root.
fn owner_root() -> (tempfile::TempDir, PathBuf, Root) {
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = base.join("root");
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = Root::open(&path).unwrap();
    (temp, base, root)
}

fn secret(text: &str) -> AccountSecret {
    AccountSecret::new(text.as_bytes().to_vec()).unwrap()
}

/// Writes one owner-only key file beside the owner root the way 2.4.4 saved it. Inputs:
/// the folder holding the root and the key text. Output: none.
fn plant_file(base: &Path, key: &str) {
    let folder = base.join(ACCOUNT_KEYS);
    std::fs::create_dir(&folder).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    let file = folder.join(NAME);
    std::fs::write(&file, key).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn a_stored_key_is_read_back_from_the_secret_store_and_leaves_no_key_file() {
    let (_temp, base, root) = owner_root();
    let credential = CredentialRef::new(NAME).unwrap();
    assert!(
        read_key(root.engine_root().unwrap(), &credential)
            .unwrap()
            .is_none()
    );
    store_key(
        root.engine_root().unwrap(),
        &credential,
        secret("sk-ant-stored"),
    )
    .unwrap();
    assert!(
        read_key(root.engine_root().unwrap(), &credential)
            .unwrap()
            .unwrap()
            == b"sk-ant-stored",
        "the stored key is read back"
    );
    assert!(!base.join(ACCOUNT_KEYS).exists());
}

#[test]
fn a_replaced_key_wins_over_a_2_4_4_key_file_and_removes_it() {
    let (_temp, base, root) = owner_root();
    let credential = CredentialRef::new(NAME).unwrap();
    plant_file(&base, "sk-ant-old");
    assert!(
        read_key(root.engine_root().unwrap(), &credential)
            .unwrap()
            .unwrap()
            == b"sk-ant-old",
        "the 2.4.4 key file is read"
    );
    replace_key(
        root.engine_root().unwrap(),
        &credential,
        secret("sk-ant-new"),
    )
    .unwrap();
    assert!(
        read_key(root.engine_root().unwrap(), &credential)
            .unwrap()
            .unwrap()
            == b"sk-ant-new",
        "the replaced key is read back"
    );
    assert!(!base.join(ACCOUNT_KEYS).join(NAME).exists());
}

#[test]
fn a_key_over_the_store_bound_is_refused_at_add_and_replace() {
    let (_temp, _base, root) = owner_root();
    let credential = CredentialRef::new(NAME).unwrap();
    let long = "k".repeat(crate::storage::account_keys::ACCOUNT_KEY_BYTES_MAX + 1);
    assert_eq!(
        store_key(root.engine_root().unwrap(), &credential, secret(&long))
            .unwrap_err()
            .0,
        "account_key_too_large"
    );
    assert_eq!(
        replace_key(root.engine_root().unwrap(), &credential, secret(&long))
            .unwrap_err()
            .0,
        "account_key_too_large"
    );
    assert!(
        read_key(root.engine_root().unwrap(), &credential)
            .unwrap()
            .is_none()
    );
}
