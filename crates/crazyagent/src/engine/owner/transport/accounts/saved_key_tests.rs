use crate::protocol::CredentialRef;
use crate::storage::account_keys::AccountKeys;
use crate::storage::account_keys::memory_store::MemoryStore;
use crate::storage::accounts::saved_key::key_present;
use kernel_security::error::StoreError;
use kernel_security::secret::SecretString;
use kernel_security::store::{SecretRef, Store, reference};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const NAMESPACE: &str = "dev.crazyagent.e0123456789ab";
const NAME: &str = "anthropic-key-0123456789abcdef0123";

/// A store that counts every value read, so a row can tell a presence check from a read.
#[derive(Default)]
struct Reads {
    inner: MemoryStore,
    gets: AtomicUsize,
    probes: AtomicUsize,
}

impl Store for Reads {
    fn put(&self, s: &str, a: &str, secret: &SecretString) -> Result<SecretRef, StoreError> {
        self.inner.put(s, a, secret)
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        self.gets.fetch_add(1, Ordering::SeqCst);
        self.inner.get(found)
    }

    fn exists(&self, found: &SecretRef) -> Result<bool, StoreError> {
        self.probes.fetch_add(1, Ordering::SeqCst);
        Ok(self
            .inner
            .items
            .lock()
            .unwrap()
            .contains_key(found.as_str()))
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        self.inner.delete(found)
    }

    fn git_credential_helper(&self, found: &SecretRef, user: &str) -> Result<String, StoreError> {
        self.inner.git_credential_helper(found, user)
    }
}

fn credential() -> CredentialRef {
    CredentialRef::new(NAME).unwrap()
}

fn fresh() -> (tempfile::TempDir, Arc<Reads>, AccountKeys) {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(Reads::default());
    let keys = AccountKeys::with_store(root.path(), store.clone(), NAMESPACE);
    (root, store, keys)
}

#[test]
fn a_saved_key_is_found_without_reading_its_value() {
    let (_root, store, keys) = fresh();
    keys.put(
        &credential(),
        &SecretString::new(b"sk-presence-0f9e8d7c6b5a".to_vec()).unwrap(),
    )
    .unwrap();
    assert!(key_present(&keys, &credential()).unwrap());
    assert_eq!(store.gets.load(Ordering::SeqCst), 0);
    assert_eq!(store.probes.load(Ordering::SeqCst), 1);
}

#[test]
fn a_key_never_saved_is_absent_without_reading_a_value() {
    let (_root, store, keys) = fresh();
    assert!(!key_present(&keys, &credential()).unwrap());
    assert_eq!(store.gets.load(Ordering::SeqCst), 0);
}

#[cfg(unix)]
#[test]
fn a_key_file_alone_counts_as_saved_without_opening_it() {
    use crate::storage::accounts::ACCOUNT_KEYS;
    use std::os::unix::fs::PermissionsExt;
    let (root, store, keys) = fresh();
    let folder = root.path().join(ACCOUNT_KEYS);
    std::fs::create_dir(&folder).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(folder.join(NAME), b"sk-file").unwrap();
    assert!(key_present(&keys, &credential()).unwrap());
    assert_eq!(store.gets.load(Ordering::SeqCst), 0);
}

#[test]
fn the_default_presence_check_answers_through_get() {
    let store = MemoryStore::default();
    let service = "dev.crazyagent.e0123456789ab.k";
    let found = reference(service, "a").unwrap();
    assert!(!store.exists(&found).unwrap());
    store
        .put(service, "a", &SecretString::new(b"x".to_vec()).unwrap())
        .unwrap();
    assert!(store.exists(&found).unwrap());
}
