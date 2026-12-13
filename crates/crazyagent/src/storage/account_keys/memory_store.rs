use kernel_security::error::StoreError;
use kernel_security::secret::SecretString;
use kernel_security::store::{SecretRef, Store, reference};
use std::collections::{BTreeMap, BTreeSet};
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

/// Every namespace's in-memory store in this test process.
static STORES: OnceLock<Mutex<BTreeMap<String, Arc<MemoryStore>>>> = OnceLock::new();

/// The one in-memory store of a namespace in this test process, made on first use, so
/// a writer and a later reader of the same engine root meet the same items. Input: the
/// namespace. Output: its store.
pub(crate) fn for_namespace(namespace: &str) -> Arc<dyn Store> {
    let store: Arc<MemoryStore> = STORES
        .get_or_init(Mutex::default)
        .lock()
        .expect("the store table lock is never poisoned")
        .entry(namespace.to_owned())
        .or_default()
        .clone();
    store
}

/// How many items of a namespace's memory store hold the given bytes. Inputs: the
/// namespace and the bytes. Output: the count, 0 for a namespace no row wrote to.
#[cfg(unix)]
pub(crate) fn holding(namespace: &str, bytes: &[u8]) -> usize {
    let stores = STORES
        .get_or_init(Mutex::default)
        .lock()
        .expect("the store table lock is never poisoned");
    stores.get(namespace).map_or(0, |store| {
        store
            .items
            .lock()
            .expect("the memory store lock is never poisoned")
            .values()
            .filter(|item| item.windows(bytes.len()).any(|window| window == bytes))
            .count()
    })
}

/// What lib rows set for a namespace's store opens: namespaces whose store does not open,
/// stores set in place of the memory store, and how many opens each namespace saw.
#[derive(Default)]
struct Seams {
    unopened: BTreeSet<String>,
    stores: BTreeMap<String, Arc<dyn Store>>,
    opens: BTreeMap<String, usize>,
}

/// The seams of this test process. Output: them, locked.
fn seams() -> std::sync::MutexGuard<'static, Seams> {
    static SEAMS: OnceLock<Mutex<Seams>> = OnceLock::new();
    SEAMS
        .get_or_init(Mutex::default)
        .lock()
        .expect("the seams lock is never poisoned")
}

/// Opens a namespace's store the way the platform open would in a lib row, and counts the
/// open. Input: the namespace. Output: none when the namespace is marked unopened, the
/// store set for it, else its memory store.
pub(crate) fn open(namespace: &str) -> Option<Arc<dyn Store>> {
    let mut seams = seams();
    *seams.opens.entry(namespace.to_owned()).or_default() += 1;
    if seams.unopened.contains(namespace) {
        return None;
    }
    if let Some(store) = seams.stores.get(namespace) {
        return Some(store.clone());
    }
    drop(seams);
    Some(for_namespace(namespace))
}

/// Marks whether a namespace's store opens. Inputs: the namespace and whether it opens.
/// Output: none.
#[cfg(unix)]
pub(crate) fn set_opens(namespace: &str, opens: bool) {
    let mut seams = seams();
    if opens {
        seams.unopened.remove(namespace);
    } else {
        seams.unopened.insert(namespace.to_owned());
    }
}

/// Sets the store a namespace opens to, in place of its memory store. Inputs: the
/// namespace and the store. Output: none.
#[cfg(unix)]
pub(crate) fn set_store(namespace: &str, store: Arc<dyn Store>) {
    seams().stores.insert(namespace.to_owned(), store);
}

/// How many times a namespace's store was opened. Input: the namespace. Output: the count.
#[cfg(unix)]
pub(crate) fn opens(namespace: &str) -> usize {
    seams().opens.get(namespace).copied().unwrap_or(0)
}
