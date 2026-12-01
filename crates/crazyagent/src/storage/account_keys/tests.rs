use super::AccountKeys;
use crate::protocol::CredentialRef;
use crate::storage::accounts::ACCOUNT_KEYS;
use kernel_security::error::StoreError;
use kernel_security::secret::SecretString;
use kernel_security::store::{SecretRef, Store, reference};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

const NAMESPACE: &str = "dev.crazyagent.e0123456789ab";
const MARKER: &str = "sk-marker-c1-0f9e8d7c6b5a49382716";

/// An in-memory credential store for lib rows, so no row touches an OS store.
/// Holds each item by reference. Output: the store, empty.
#[derive(Default)]
struct MemoryStore {
    items: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl Store for MemoryStore {
    fn put(
        &self,
        service: &str,
        account: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        let found = reference(service, account)?;
        self.items
            .lock()
            .unwrap()
            .insert(found.as_str().to_owned(), secret.expose().as_bytes().to_vec());
        Ok(found)
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        let bytes = self.items.lock().unwrap().get(found.as_str()).cloned();
        bytes.map_or_else(
            || Err(StoreError::code("credential_missing")),
            SecretString::stored,
        )
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        self.items.lock().unwrap().remove(found.as_str());
        Ok(())
    }

    fn git_credential_helper(
        &self,
        _found: &SecretRef,
        _username: &str,
    ) -> Result<String, StoreError> {
        Err(StoreError::code("credential_store_unavailable"))
    }
}

fn reference_of() -> CredentialRef {
    CredentialRef::new("anthropic-key-0123456789abcdef0123").unwrap()
}

#[test]
fn a_key_put_is_read_back_by_reference_and_never_written_to_a_file() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(MemoryStore::default());
    let keys = AccountKeys::with_store(root.path(), store.clone(), NAMESPACE);
    let key = SecretString::new(MARKER.as_bytes().to_vec()).unwrap();
    keys.put(&reference_of(), &key).unwrap();
    let read = keys.get(&reference_of()).unwrap().unwrap();
    assert_eq!(read.expose(), MARKER);
    assert_eq!(store.items.lock().unwrap().len(), 1);
    assert!(!root.path().join(ACCOUNT_KEYS).exists());
}
