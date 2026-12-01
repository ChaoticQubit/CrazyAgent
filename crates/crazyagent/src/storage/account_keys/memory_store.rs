use kernel_security::error::StoreError;
use kernel_security::secret::SecretString;
use kernel_security::store::{SecretRef, Store, reference};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

/// An in-memory credential store for lib rows, so no lib row opens an OS store. Holds
/// each item's bytes by its reference text.
#[derive(Default)]
pub(crate) struct MemoryStore {
    pub(crate) items: Mutex<BTreeMap<String, Vec<u8>>>,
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
            .expect("the memory store lock is never poisoned")
            .insert(
                found.as_str().to_owned(),
                secret.expose().as_bytes().to_vec(),
            );
        Ok(found)
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        let bytes = self
            .items
            .lock()
            .expect("the memory store lock is never poisoned")
            .get(found.as_str())
            .cloned();
        bytes.map_or_else(
            || Err(StoreError::code("credential_missing")),
            SecretString::stored,
        )
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        self.items
            .lock()
            .expect("the memory store lock is never poisoned")
            .remove(found.as_str());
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

/// The one in-memory store of a namespace in this test process, made on first use, so
/// a writer and a later reader of the same engine root meet the same items. Input: the
/// namespace. Output: its store.
pub(crate) fn for_namespace(namespace: &str) -> Arc<dyn Store> {
    static STORES: OnceLock<Mutex<BTreeMap<String, Arc<MemoryStore>>>> = OnceLock::new();
    let store: Arc<MemoryStore> = STORES
        .get_or_init(Mutex::default)
        .lock()
        .expect("the store table lock is never poisoned")
        .entry(namespace.to_owned())
        .or_default()
        .clone();
    store
}
