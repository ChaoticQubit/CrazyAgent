use super::git_helper::helper_value;
use super::{SecretRef, Store, checked_name, parts, reference};
use crate::error::StoreError;
use crate::secret::SecretString;
use keyring_core::{CredentialStore, Entry};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::sync_channel;
use std::time::Duration;

const NAMESPACE_ROOT: &str = "dev.crazyagent.";

pub(super) type Connect = fn() -> keyring_core::Result<Arc<CredentialStore>>;
pub(super) type EntryFor = fn(&CredentialStore, &str, &str) -> keyring_core::Result<Entry>;

/// The Linux Secret Service or Windows Credential Manager as a credential store, through
/// the keyring-core store crates. Only services under this store's `dev.crazyagent.`
/// namespace are read, written or deleted. Its git helper runs the engine executable's
/// `git-credential` command, which reads the item itself, so no secret leaves the store
/// through an argument, an environment variable or a git config file.
pub struct OsKeyring {
    namespace: String,
    executable: PathBuf,
    store: Arc<CredentialStore>,
    entry_for: EntryFor,
    step_time: Option<Duration>,
}

impl OsKeyring {
    /// Checks the namespace and connects to the platform store under the step limit.
    /// Inputs: namespace, helper executable, the platform's connect and entry builders,
    /// and the step limit (None runs calls on the caller's thread). Output: the store, or
    /// `credential_namespace_refused` / `credential_store_unavailable`.
    pub(super) fn new(
        namespace: &str,
        executable: &Path,
        connect: Connect,
        entry_for: EntryFor,
        step_time: Option<Duration>,
    ) -> Result<Self, StoreError> {
        let namespace = checked_namespace(namespace)?;
        let store = bounded(step_time, move || connect().map_err(|_| unavailable()))?;
        Ok(Self {
            namespace: namespace.to_owned(),
            executable: executable.to_path_buf(),
            store,
            entry_for,
            step_time,
        })
    }

    fn entry(&self, service: &str, account: &str) -> Result<Entry, StoreError> {
        (self.entry_for)(&*self.store, service, account).map_err(failure)
    }

    fn owned_entry(&self, reference: &SecretRef) -> Result<Entry, StoreError> {
        let (service, account) = parts(reference)?;
        self.entry(owned_service(&self.namespace, service)?, account)
    }
}

impl Store for OsKeyring {
    fn put(
        &self,
        service: &str,
        account: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        let service = owned_service(&self.namespace, service)?;
        let account = checked_name(account)?;
        let found = reference(service, account)?;
        let entry = self.entry(service, account)?;
        let copy = SecretString::stored(secret.expose().as_bytes().to_vec())?;
        bounded(self.step_time, move || {
            entry.set_secret(copy.expose().as_bytes()).map_err(failure)
        })?;
        Ok(found)
    }

    fn get(&self, reference: &SecretRef) -> Result<SecretString, StoreError> {
        let entry = self.owned_entry(reference)?;
        bounded(self.step_time, move || {
            SecretString::stored(entry.get_secret().map_err(failure)?)
        })
    }

    fn exists(&self, reference: &SecretRef) -> Result<bool, StoreError> {
        let entry = self.owned_entry(reference)?;
        bounded(self.step_time, move || match entry.get_attributes() {
            Ok(_) => Ok(true),
            Err(keyring_core::Error::NoEntry) => Ok(false),
            Err(error) => Err(failure(error)),
        })
    }

    fn delete(&self, reference: &SecretRef) -> Result<(), StoreError> {
        let entry = self.owned_entry(reference)?;
        bounded(self.step_time, move || match entry.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(failure(error)),
        })
    }

    fn git_credential_helper(
        &self,
        reference: &SecretRef,
        username: &str,
    ) -> Result<String, StoreError> {
        let (service, _) = parts(reference)?;
        owned_service(&self.namespace, service)?;
        helper_value(&self.executable, &self.namespace, reference, username, None)
    }
}

fn checked_namespace(namespace: &str) -> Result<&str, StoreError> {
    let namespace = checked_name(namespace)?;
    if !namespace.starts_with(NAMESPACE_ROOT) || namespace.len() == NAMESPACE_ROOT.len() {
        return Err(StoreError::code("credential_namespace_refused"));
    }
    Ok(namespace)
}

fn owned_service<'a>(namespace: &str, service: &'a str) -> Result<&'a str, StoreError> {
    let service = checked_name(service)?;
    let inside = service
        .strip_prefix(namespace)
        .is_some_and(|rest| rest.starts_with('.') && rest.len() > 1);
    if !inside {
        return Err(StoreError::code("credential_namespace_refused"));
    }
    Ok(service)
}

fn bounded<T: Send + 'static>(
    step_time: Option<Duration>,
    work: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    let Some(step_time) = step_time else {
        return work();
    };
    let (sender, receiver) = sync_channel(1);
    std::thread::Builder::new()
        .name("crazyagent-credential-store".to_owned())
        .spawn(move || {
            let _ = sender.send(work());
        })
        .map_err(|_| unavailable())?;
    receiver
        .recv_timeout(step_time)
        .map_err(|_| unavailable())?
}

fn failure(error: keyring_core::Error) -> StoreError {
    match error {
        keyring_core::Error::NoEntry => StoreError::code("credential_missing"),
        keyring_core::Error::Ambiguous(_) => StoreError::code("credential_ambiguous"),
        _ => unavailable(),
    }
}

fn unavailable() -> StoreError {
    StoreError::code("credential_store_unavailable")
}

#[cfg(test)]
mod tests;
