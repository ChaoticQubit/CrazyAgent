use crate::engine::EngineError;
use crate::engine::owner::failure;
use crate::protocol::CredentialRef;
use kernel_security::secret::{SECRET_BYTES_MAX, SecretString};
use kernel_security::store::{Store, checked_name, reference};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use subtle::ConstantTimeEq;

/// The most bytes of one account key: the most the platform secret store holds.
pub(crate) const ACCOUNT_KEY_BYTES_MAX: usize = SECRET_BYTES_MAX;

/// The store service leaf every account key lives under, beside GitHub's in the engine
/// root's namespace.
const SERVICE_LEAF: &str = "account-key";

/// The hex digits of a credential reference's SHA-256 that name its store item.
const NAME_HEX_DIGITS: usize = 40;

/// The length of one store account name: `k` and the hex digits.
pub(crate) const ACCOUNT_NAME_BYTES: usize = 1 + NAME_HEX_DIGITS;

/// Model account keys of one engine root, kept in the platform secret store under the
/// root's namespace, with the owner-only key file read only while one still exists.
/// Nothing here writes a key file. Built by [`AccountKeys::open`], or with a given store.
pub(crate) struct AccountKeys {
    pub(super) root: PathBuf,
    service: String,
    pub(super) store: Option<Arc<dyn Store>>,
}

impl AccountKeys {
    /// Opens the account keys of an engine root in this computer's secret store, under the
    /// namespace of the root's resolved path, so a linked and a real path share one store. A
    /// root that does not resolve, or a store that cannot open, leaves only the key files
    /// readable and logs a code. Input: the engine root. Output: the keys.
    pub(crate) fn open(root: &Path) -> Self {
        let Ok(resolved) = std::fs::canonicalize(root) else {
            eprintln!("account_key_root_unresolved");
            return Self::build(root, None, &crate::github::namespace(root));
        };
        let namespace = crate::github::namespace(&resolved);
        let store = platform_store(&namespace);
        Self::build(&resolved, store, &namespace)
    }

    /// Builds the account keys of an engine root over a given store. Inputs: the engine
    /// root, the store and its namespace. Output: the keys.
    #[cfg(test)]
    pub(crate) fn with_store(root: &Path, store: Arc<dyn Store>, namespace: &str) -> Self {
        Self::build(root, Some(store), namespace)
    }

    /// Builds the account keys of an engine root whose store did not open. Inputs: the
    /// engine root and the namespace. Output: the keys, reading key files only.
    #[cfg(test)]
    pub(crate) fn without_store(root: &Path, namespace: &str) -> Self {
        Self::build(root, None, namespace)
    }

    /// Builds the keys from their parts. Inputs: the engine root, the store when it
    /// opened, and the namespace. Output: the keys.
    fn build(root: &Path, store: Option<Arc<dyn Store>>, namespace: &str) -> Self {
        let service = format!("{namespace}.{SERVICE_LEAF}");
        assert!(checked_name(&service).is_ok());
        Self {
            root: root.to_path_buf(),
            service,
            store,
        }
    }

    /// Saves or replaces one account key in the store. Inputs: the credential reference
    /// and the key. Output: Ok, `account_key_too_large` for a key over
    /// [`ACCOUNT_KEY_BYTES_MAX`], or `credential_store_unavailable`.
    pub(crate) fn put(
        &self,
        credential: &CredentialRef,
        key: &SecretString,
    ) -> Result<(), EngineError> {
        if key.expose().len() > ACCOUNT_KEY_BYTES_MAX {
            return Err(failure("account_key_too_large"));
        }
        let store = self.store()?;
        let found = store.put(&self.service, &account_name(credential), key)?;
        assert_eq!(found.as_str(), self.item(credential)?.as_str());
        Ok(())
    }

    /// Reads one account key: from the store, else from its owner-only key file while one
    /// exists. Input: the credential reference. Output: the key, none when neither holds
    /// it, `account_key_too_large`, the store's failure, or the key file's refusal.
    pub(crate) fn get(
        &self,
        credential: &CredentialRef,
    ) -> Result<Option<SecretString>, EngineError> {
        if let Some(store) = &self.store {
            match store.get(&self.item(credential)?) {
                Ok(key) if key.expose().len() > ACCOUNT_KEY_BYTES_MAX => {
                    return Err(failure("account_key_too_large"));
                }
                Ok(key) => return Ok(Some(key)),
                Err(missing) if missing.0 == "credential_missing" => {}
                Err(failed) => return Err(failed.into()),
            }
        }
        super::accounts::read_key_file(&self.root, credential)
    }

    /// Removes one account key's file when one is left, then its store item. A store that
    /// did not open still loses the file but refuses, so the caller keeps its note. Input:
    /// the credential reference. Output: Ok when both are gone, including when either was
    /// never there, or the first failure, `credential_store_unavailable` without a store.
    pub(crate) fn remove(&self, credential: &CredentialRef) -> Result<(), EngineError> {
        super::accounts::remove_key_file(&self.root, credential.as_str())?;
        self.store()?.delete(&self.item(credential)?)?;
        Ok(())
    }

    /// Writes one key the store holds back as its owner-only key file for a 2.4 engine, which
    /// reads keys only from files; the item stays. A file already there or a missing item is
    /// left alone, and a file reading back other bytes is deleted. Input: the reference.
    /// Output: whether a file was written, `credential_store_unavailable`,
    /// `account_key_write_back_mismatch`, or the store's or the key file's failure.
    #[cfg(unix)]
    pub(crate) fn write_back(&self, credential: &CredentialRef) -> Result<bool, EngineError> {
        let store = self.store()?;
        if super::accounts::read_key_file(&self.root, credential)?.is_some() {
            return Ok(false);
        }
        let key = match store.get(&self.item(credential)?) {
            Ok(key) => key,
            Err(missing) if missing.0 == "credential_missing" => return Ok(false),
            Err(failed) => return Err(failed.into()),
        };
        if key.expose().len() > ACCOUNT_KEY_BYTES_MAX {
            return Err(failure("account_key_too_large"));
        }
        let folder = super::accounts::ACCOUNT_KEYS;
        let bytes = key.expose().as_bytes().to_vec();
        super::accounts::replace_key_in(&self.root, folder, credential, bytes)?;
        let written = super::accounts::read_key_file(&self.root, credential)?;
        if !written.is_some_and(|written| same_key(&key, &written)) {
            super::accounts::remove_key_file(&self.root, credential.as_str())?;
            return Err(failure("account_key_write_back_mismatch"));
        }
        Ok(true)
    }

    /// Moves every key file of the engine root into the store, one way. Output: what moved,
    /// what stayed, and the code lines it logged.
    #[cfg(test)]
    pub(crate) fn move_files(&self) -> Moved {
        match super::accounts::key_file_names(&self.root) {
            Ok(names) => self.move_named(&names),
            Err(failed) => Moved {
                lines: vec![failed.0],
                ..Moved::default()
            },
        }
    }

    /// Moves the named key files into the store, each kept on any failure, every file kept
    /// with one code line when the store did not open. Input: the key names. Output: what
    /// moved, what stayed, and the code lines.
    fn move_named(&self, names: &[String]) -> Moved {
        let mut moved = Moved::default();
        if names.is_empty() {
            return moved;
        }
        let Some(store) = &self.store else {
            moved.kept = names.len();
            moved.lines.push("credential_store_unavailable".to_owned());
            return moved;
        };
        for name in names {
            match self.move_file(store, name, &mut moved.lines) {
                Ok(true) => moved.moved += 1,
                Ok(false) => {}
                Err(failed) => {
                    moved.kept += 1;
                    moved.lines.push(failed.0);
                }
            }
        }
        assert!(moved.moved + moved.kept <= names.len());
        moved
    }

    /// Moves one key file: a size check before any read, the owner-only read, then the store's
    /// item for the key. A held item is never overwritten: equal, the file goes; different, the
    /// file stays as a conflict. A missing item gets the put and a read-back compared in
    /// constant time, a mismatch deleting it, before the file goes with its folder synced.
    /// Inputs: the store, the key name and the lines to log to. Output: true once moved, false
    /// when the file is gone, else the step's failure.
    fn move_file(
        &self,
        store: &Arc<dyn Store>,
        name: &str,
        lines: &mut Vec<String>,
    ) -> Result<bool, EngineError> {
        let credential =
            CredentialRef::new(name).map_err(|_| failure("account_key_reference_invalid"))?;
        let Some(len) = super::accounts::key_file_len(&self.root, &credential)? else {
            return Ok(false);
        };
        if len > ACCOUNT_KEY_BYTES_MAX as u64 {
            return Err(failure("account_key_too_large"));
        }
        let Some(key) = super::accounts::read_key_file(&self.root, &credential)? else {
            return Ok(false);
        };
        let item = self.item(&credential)?;
        match store.get(&item) {
            Ok(held) if same_key(&key, &held) => {}
            Ok(_) => return Err(failure("account_key_move_conflict")),
            Err(missing) if missing.0 == "credential_missing" => {
                self.put(&credential, &key)?;
                if !same_key(&key, &store.get(&item)?) {
                    if let Err(failed) = store.delete(&item) {
                        lines.push(failed.0);
                    }
                    return Err(failure("account_key_move_mismatch"));
                }
            }
            Err(failed) => return Err(failed.into()),
        }
        super::accounts::remove_key_synced(&self.root, name)?;
        Ok(true)
    }

    /// The store item of one credential reference. Input: the reference. Output: the
    /// item's reference.
    pub(super) fn item(
        &self,
        credential: &CredentialRef,
    ) -> Result<kernel_security::store::SecretRef, EngineError> {
        Ok(reference(&self.service, &account_name(credential))?)
    }

    /// The store, or `credential_store_unavailable` when it did not open. Output: the store.
    fn store(&self) -> Result<&Arc<dyn Store>, EngineError> {
        self.store
            .as_ref()
            .ok_or_else(|| failure("credential_store_unavailable"))
    }
}

/// What one move of key files did: how many keys moved to the store, how many files
/// stayed, and the code lines logged, none of which carries a key byte.
#[derive(Default)]
pub(crate) struct Moved {
    pub(crate) moved: usize,
    pub(crate) kept: usize,
    pub(crate) lines: Vec<String>,
}

/// Moves the engine root's 2.4.4 key files into the secret store when the engine opens for
/// writing, logging only codes and never failing the open. A root with no key file opens no
/// store. Input: the engine root. Output: none.
pub(crate) fn move_files_at_start(root: &Path) {
    let moved = match super::accounts::key_file_names(root) {
        Ok(names) if names.is_empty() => return,
        Ok(names) => AccountKeys::open(root).move_named(&names),
        Err(failed) => Moved {
            lines: vec![failed.0],
            ..Moved::default()
        },
    };
    for line in &moved.lines {
        eprintln!("{line}");
    }
}

/// Whether two keys hold the same bytes, compared in constant time over the bytes, so the
/// compare tells no matching prefix. Inputs: the two keys. Output: the answer.
fn same_key(one: &SecretString, other: &SecretString) -> bool {
    bool::from(one.expose().as_bytes().ct_eq(other.expose().as_bytes()))
}

/// Runs secret store work on the blocking pool, so a store that waits, on an unlock prompt
/// or a slow keyring, never holds an async worker and the caller's timer still fires. A panic
/// in the work goes on as that panic. Input: the work. Output: its result, or
/// `account_key_task_failed` when the runtime stops before it runs.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, EngineError> {
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => Ok(done),
        Err(failed) if failed.is_panic() => std::panic::resume_unwind(failed.into_panic()),
        Err(_) => Err(failure("account_key_task_failed")),
    }
}

/// Names the store item of one credential reference: `k` and the first 40 hex digits of
/// the reference's SHA-256, so every reference, a legacy one too, maps to one store name.
/// Input: the reference. Output: the 41-byte name.
pub(crate) fn account_name(credential: &CredentialRef) -> String {
    let digest = Sha256::digest(credential.as_str().as_bytes());
    let mut name = String::with_capacity(ACCOUNT_NAME_BYTES);
    name.push('k');
    for byte in &digest[..NAME_HEX_DIGITS / 2] {
        name.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        name.push(char::from(b"0123456789abcdef"[usize::from(byte & 0x0f)]));
    }
    assert_eq!(name.len(), ACCOUNT_NAME_BYTES);
    assert!(checked_name(&name).is_ok());
    name
}

/// Opens this computer's secret store for a namespace, logging only the failure's code
/// when it cannot open. Input: the namespace. Output: the store, or none when it cannot
/// open.
#[cfg(not(test))]
fn platform_store(namespace: &str) -> Option<Arc<dyn Store>> {
    #[cfg(feature = "test-support")]
    farm_gate::check();
    match crate::credentials::platform_store(namespace) {
        Ok(store) => Some(store),
        Err(failed) => {
            eprintln!("{}", failed.0);
            None
        }
    }
}

/// The in-memory store lib rows use for a namespace, so no lib row opens an OS store, with
/// the seams a row set for it. Input: the namespace. Output: that namespace's store, or none
/// when a row marked it unopened.
#[cfg(test)]
fn platform_store(namespace: &str) -> Option<Arc<dyn Store>> {
    memory_store::open(namespace)
}

#[cfg(all(feature = "test-support", not(test)))]
pub mod farm_gate;
#[cfg(test)]
pub(crate) mod memory_store;
#[cfg(test)]
mod move_tests;
#[cfg(test)]
mod tests;
