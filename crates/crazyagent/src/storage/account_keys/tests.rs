#[cfg(unix)]
use super::ACCOUNT_KEY_BYTES_MAX;
use super::memory_store::MemoryStore;
use super::{ACCOUNT_NAME_BYTES, AccountKeys, account_name};
use crate::protocol::CredentialRef;
use crate::storage::accounts::ACCOUNT_KEYS;
use kernel_security::secret::SecretString;
use kernel_security::store::checked_name;
use std::sync::Arc;

const NAMESPACE: &str = "dev.crazyagent.e0123456789ab";
const MARKER: &str = "sk-marker-c1-0f9e8d7c6b5a49382716";
const NAME: &str = "anthropic-key-0123456789abcdef0123";

fn reference_of() -> CredentialRef {
    CredentialRef::new(NAME).unwrap()
}

fn marker() -> SecretString {
    SecretString::new(MARKER.as_bytes().to_vec()).unwrap()
}

/// Account keys of a fresh engine root over a fresh in-memory store. Output: the root,
/// the store and the keys.
fn fresh() -> (tempfile::TempDir, Arc<MemoryStore>, AccountKeys) {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let keys = AccountKeys::with_store(root.path(), store.clone(), NAMESPACE);
    (root, store, keys)
}

/// Writes one owner-only key file the way 2.4.4 saved it. Inputs: the engine root and
/// the key bytes. Output: none.
#[cfg(unix)]
fn plant_file(root: &std::path::Path, key: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    let folder = root.join(ACCOUNT_KEYS);
    std::fs::create_dir(&folder).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    let file = folder.join(NAME);
    std::fs::write(&file, key).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn a_key_put_is_read_back_by_reference_and_never_written_to_a_file() {
    let (root, store, keys) = fresh();
    keys.put(&reference_of(), &marker()).unwrap();
    let read = keys.get(&reference_of()).unwrap().unwrap();
    assert!(read.expose() == MARKER, "the key put is read back");
    assert_eq!(store.items.lock().unwrap().len(), 1);
    assert!(!root.path().join(ACCOUNT_KEYS).exists());
}

#[test]
fn a_key_never_saved_reads_as_none() {
    let (_root, _store, keys) = fresh();
    assert!(keys.get(&reference_of()).unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn a_key_left_in_its_file_is_read_while_the_store_misses_it() {
    let (root, _store, keys) = fresh();
    plant_file(root.path(), MARKER.as_bytes());
    assert!(
        keys.get(&reference_of()).unwrap().unwrap().expose() == MARKER,
        "the key left in its file is read"
    );
}

#[cfg(unix)]
#[test]
fn a_key_over_1024_bytes_is_refused_as_the_file_reader_already_refuses_it() {
    let (root, store, keys) = fresh();
    let long = vec![b'k'; ACCOUNT_KEY_BYTES_MAX + 1];
    let held = SecretString::bearer(long.clone()).unwrap();
    assert_eq!(
        keys.put(&reference_of(), &held).unwrap_err().0,
        "account_key_too_large"
    );
    assert!(store.items.lock().unwrap().is_empty());
    plant_file(root.path(), &long);
    assert_eq!(
        crate::storage::accounts::read_key_file(root.path(), &reference_of())
            .unwrap_err()
            .0,
        "account_key_store_unsafe"
    );
}

#[cfg(unix)]
#[test]
fn a_store_that_did_not_open_refuses_a_put_and_still_reads_the_key_file() {
    let root = tempfile::tempdir().unwrap();
    let keys = AccountKeys::without_store(root.path(), NAMESPACE);
    assert_eq!(
        keys.put(&reference_of(), &marker()).unwrap_err().0,
        "credential_store_unavailable"
    );
    assert!(keys.get(&reference_of()).unwrap().is_none());
    plant_file(root.path(), MARKER.as_bytes());
    assert!(
        keys.get(&reference_of()).unwrap().unwrap().expose() == MARKER,
        "the key left in its file is read"
    );
}

#[cfg(unix)]
#[test]
fn a_removed_key_leaves_no_store_item_and_no_file() {
    let (root, store, keys) = fresh();
    keys.put(&reference_of(), &marker()).unwrap();
    plant_file(root.path(), MARKER.as_bytes());
    keys.remove(&reference_of()).unwrap();
    assert!(store.items.lock().unwrap().is_empty());
    assert!(!root.path().join(ACCOUNT_KEYS).join(NAME).exists());
    assert!(keys.get(&reference_of()).unwrap().is_none());
    keys.remove(&reference_of()).unwrap();
}

#[test]
fn every_reference_a_legacy_one_too_maps_to_one_41_byte_store_name() {
    let names = [NAME, "Legacy:Key.REF", "a", &"x".repeat(128)];
    let mut seen = std::collections::BTreeSet::new();
    for text in names {
        let name = account_name(&CredentialRef::new(text).unwrap());
        assert_eq!(name.len(), ACCOUNT_NAME_BYTES);
        assert!(name.starts_with('k'));
        assert!(checked_name(&name).is_ok());
        assert!(seen.insert(name));
    }
    let again = account_name(&reference_of());
    assert!(seen.contains(&again));
}

#[cfg(unix)]
#[test]
fn no_failure_text_of_a_key_path_carries_a_key_byte() {
    let (root, _store, keys) = fresh();
    let mut texts = Vec::new();
    let long =
        SecretString::bearer(format!("{MARKER}{}", "k".repeat(ACCOUNT_KEY_BYTES_MAX)).into_bytes())
            .unwrap();
    texts.push(format!("{:?}", keys.put(&reference_of(), &long)));
    let without = AccountKeys::without_store(root.path(), NAMESPACE);
    texts.push(format!("{:?}", without.put(&reference_of(), &marker())));
    plant_file(root.path(), format!("{MARKER} bad").as_bytes());
    texts.push(format!(
        "{:?}",
        keys.get(&reference_of()).map(|key| key.is_some())
    ));
    keys.put(&reference_of(), &marker()).unwrap();
    texts.push(format!(
        "{:?}",
        keys.get(&reference_of())
            .map(|key| key.map(|held| format!("{held:?}")))
    ));
    let hits = texts.iter().filter(|text| text.contains(MARKER)).count();
    assert_eq!(hits, 0, "{} failure texts checked", texts.len());
    assert_eq!(texts.len(), 4);
}

#[cfg(unix)]
#[test]
fn a_key_put_through_a_linked_root_is_read_and_removed_through_its_real_path() {
    let parent = tempfile::tempdir().unwrap();
    let real = parent.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let link = parent.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    AccountKeys::open(&link)
        .put(&reference_of(), &marker())
        .unwrap();
    let read = AccountKeys::open(&real).get(&reference_of()).unwrap();
    assert!(
        read.is_some_and(|key| key.expose() == MARKER),
        "the real path reads the key put through the link"
    );
    AccountKeys::open(&real).remove(&reference_of()).unwrap();
    assert!(
        AccountKeys::open(&link)
            .get(&reference_of())
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_root_that_does_not_resolve_opens_no_store_refuses_a_put_and_reads_no_key() {
    let parent = tempfile::tempdir().unwrap();
    let gone = parent.path().join("gone");
    let keys = AccountKeys::open(&gone);
    assert!(keys.store.is_none());
    assert_eq!(
        keys.put(&reference_of(), &marker()).unwrap_err().0,
        "credential_store_unavailable"
    );
    assert!(keys.get(&reference_of()).unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn a_store_that_did_not_open_removes_the_key_file_and_refuses_the_remove() {
    let root = tempfile::tempdir().unwrap();
    plant_file(root.path(), MARKER.as_bytes());
    let keys = AccountKeys::without_store(root.path(), NAMESPACE);
    assert_eq!(
        keys.remove(&reference_of()).unwrap_err().0,
        "credential_store_unavailable"
    );
    assert!(!root.path().join(ACCOUNT_KEYS).join(NAME).exists());
}

#[test]
fn store_work_runs_off_the_async_worker() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let worker = std::thread::current().id();
    let ran_on = runtime
        .block_on(super::blocking(|| std::thread::current().id()))
        .unwrap();
    assert_ne!(ran_on, worker);
}

#[test]
#[should_panic(expected = "store work panicked")]
fn a_panic_in_store_work_goes_on_as_that_panic() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let _: Result<(), _> = runtime.block_on(super::blocking(|| panic!("store work panicked")));
}

#[test]
fn the_store_account_name_of_the_wall_reference_is_k_and_40_hex_digits_of_its_sha256() {
    let credential = CredentialRef::new("account-key-wall").unwrap();
    assert_eq!(
        account_name(&credential),
        "k44c89fb060a7291be79a7d5dd1103576de74c406"
    );
}
