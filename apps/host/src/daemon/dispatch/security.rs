use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use kernel_sandbox::egress::Curl;
use kernel_security::error::StoreError;
use kernel_security::net::CaptureRules;
use kernel_security::secret::SecretString;
use kernel_security::secrets::{Handles, OwnerEntry, Scopes, Secrets};
use kernel_security::store::{SecretRef, Store};
use sha2::{Digest, Sha256};

/// The process-wide parts the `secrets` and `net` providers of each call are built from:
/// the OS credential store under this state root's own namespace, one scope per bundled
/// plugin, the handles minted so far, and an egress and capture rules that list what the
/// bundled manifests list, which is no host.
pub(super) struct Security {
    store: OsStore,
    namespace: String,
    scopes: Scopes,
    handles: Mutex<Handles>,
    egress: Curl,
    rules: CaptureRules,
}

impl Security {
    /// The parts of one state root. The credential store is opened on the first call that
    /// reaches it, never at start.
    pub(super) fn new(state_root: &Path) -> Self {
        let namespace = namespace(state_root);
        let scopes: Vec<_> = BUNDLED_GRANTS
            .iter()
            .map(|grant| (grant.plugin, grant.plugin))
            .collect();
        Self {
            store: OsStore {
                namespace: namespace.clone(),
                opened: OnceLock::new(),
            },
            namespace,
            scopes: Scopes::new(&scopes).expect("bundled plugin ids are distinct store names"),
            handles: Mutex::new(Handles::new()),
            egress: Curl::with_hosts(&[]),
            rules: CaptureRules::new(&[]).expect("no capture rows build"),
        }
    }

    /// The secrets module of one call, with the owner's paste when the call carried one.
    /// Without it `secrets.put_from_owner` is refused `secret_owner_entry_missing`.
    pub(super) fn secrets(&self, paste: Option<OwnerEntry>) -> Secrets<'_> {
        Secrets::for_request(
            &self.store,
            &self.namespace,
            &self.scopes,
            &self.handles,
            paste,
        )
    }

    pub(super) fn egress(&self) -> &Curl {
        &self.egress
    }

    pub(super) fn rules(&self) -> &CaptureRules {
        &self.rules
    }

    /// Puts another store in the place of the OS one, so no test reaches the owner's.
    #[cfg(test)]
    pub(super) fn use_store(&self, store: Arc<dyn Store>) {
        assert!(self.store.opened.set(Ok(store)).is_ok(), "no store is open");
    }
}

/// `dev.crazyagent.e` and 12 hex digits of the state root's SHA-256, so two state roots
/// never share an item.
fn namespace(state_root: &Path) -> String {
    let digest = Sha256::digest(state_root.as_os_str().as_encoded_bytes());
    let hex: String = digest[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("dev.crazyagent.e{hex}")
}

struct OsStore {
    namespace: String,
    opened: OnceLock<Result<Arc<dyn Store>, StoreError>>,
}

impl OsStore {
    fn open(&self) -> Result<&dyn Store, StoreError> {
        match self.opened.get_or_init(|| platform(&self.namespace)) {
            Ok(store) => Ok(store.as_ref()),
            Err(error) => Err(error.clone()),
        }
    }
}

/// The macOS Keychain, in the default keychain of the owner's `HOME`.
#[cfg(target_os = "macos")]
fn platform(namespace: &str) -> Result<Arc<dyn Store>, StoreError> {
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .filter(|home| home.is_absolute())
        .ok_or_else(|| StoreError::code("credential_store_unavailable"))?;
    Ok(Arc::new(kernel_security::store::macos::Keychain::in_home(
        namespace, &home,
    )?))
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn platform(namespace: &str) -> Result<Arc<dyn Store>, StoreError> {
    kernel_security::store::open_os_keyring(namespace)
}

impl Store for OsStore {
    fn put(
        &self,
        service: &str,
        account: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        self.open()?.put(service, account, secret)
    }

    fn get(&self, reference: &SecretRef) -> Result<SecretString, StoreError> {
        self.open()?.get(reference)
    }

    fn exists(&self, reference: &SecretRef) -> Result<bool, StoreError> {
        self.open()?.exists(reference)
    }

    fn delete(&self, reference: &SecretRef) -> Result<(), StoreError> {
        self.open()?.delete(reference)
    }

    fn git_credential_helper(
        &self,
        reference: &SecretRef,
        username: &str,
    ) -> Result<String, StoreError> {
        self.open()?.git_credential_helper(reference, username)
    }
}
