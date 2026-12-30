use std::fmt::Write as _;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use kernel_plugin_host::generated::permissions::{
    BUNDLED_CAPTURES, BUNDLED_GRANTS, BUNDLED_HOSTS, BUNDLED_SENDS,
};
use kernel_sandbox::egress::Curl;
use kernel_security::error::StoreError;
use kernel_security::net::CaptureRules;
use kernel_security::net::request::Egress;
use kernel_security::secret::SecretString;
use kernel_security::secrets::{Handles, OwnerEntry, Scopes, Secrets};
use kernel_security::store::{SecretRef, Store};
use sha2::{Digest, Sha256};

/// The process-wide parts the `secrets` and `net` providers of each call are built from:
/// the OS credential store under this state root's own namespace, one scope per bundled
/// plugin, the handles minted so far, and an egress and capture rules that list what the
/// bundled manifests list.
pub(crate) struct Security {
    store: OsStore,
    namespace: String,
    scopes: Scopes,
    handles: Mutex<Handles>,
    egress: Box<dyn Egress + Send + Sync>,
    rules: CaptureRules,
}

impl Security {
    /// The parts of one state root. The credential store is opened on the first call that
    /// reaches it, never at start.
    pub(crate) fn new(state_root: &Path) -> Self {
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
            egress: Box::new(Curl::with_hosts(&BUNDLED_HOSTS)),
            rules: CaptureRules::new(&BUNDLED_CAPTURES)
                .and_then(|rules| rules.with_sends(&BUNDLED_SENDS))
                .expect("the bundled manifests hold valid capture rows"),
        }
    }

    /// The secrets module of one call, with the owner's paste when the call carried one.
    /// Without it `secrets.put_from_owner` is refused `secret_owner_entry_missing`.
    pub(crate) fn secrets(&self, paste: Option<OwnerEntry>) -> Secrets<'_> {
        Secrets::for_request(
            &self.store,
            &self.namespace,
            &self.scopes,
            &self.handles,
            paste,
        )
    }

    pub(crate) fn egress(&self) -> &dyn Egress {
        self.egress.as_ref()
    }

    /// Puts another egress in the place of curl, so no test reaches the network.
    #[cfg(test)]
    pub(crate) fn use_egress(&mut self, egress: Box<dyn Egress + Send + Sync>) {
        self.egress = egress;
    }

    pub(crate) fn rules(&self) -> &CaptureRules {
        &self.rules
    }

    /// Puts another store in the place of the OS one, so no test reaches the owner's.
    #[cfg(test)]
    pub(crate) fn use_store(&self, store: Arc<dyn Store>) {
        assert!(self.store.opened.set(Ok(store)).is_ok(), "no store is open");
    }
}

/// The model access plugin, which saves an account's key as `account-` and its number.
#[cfg(unix)]
const KEY_OWNER: &str = "model-access";

/// The owner's saved model keys, read for the key relay only. It holds handles of its own,
/// so nothing a plugin can call reaches what it reads.
#[cfg(unix)]
pub(crate) struct SavedKeys(Security);

#[cfg(unix)]
impl SavedKeys {
    /// The keys of one state root.
    pub(crate) fn new(state_root: &Path) -> Self {
        Self(Security::new(state_root))
    }

    /// Reads keys from another store, so no test reaches the owner's.
    #[cfg(test)]
    pub(crate) fn holding(state_root: &Path, store: Arc<dyn Store>) -> Self {
        let keys = Self::new(state_root);
        keys.0.use_store(store);
        keys
    }
}

#[cfg(unix)]
impl SavedKeys {
    /// The saved value of one key of an MCP server. Inputs: the server, its address, none for
    /// a command, and the name the value is stored under. Output: the value, or none when it
    /// is not there or was stored for another server or address.
    pub(crate) fn server_key(
        &self,
        server: &str,
        url: Option<&str>,
        kept: &str,
    ) -> Option<SecretString> {
        server_key(&self.0, server, url, kept)
    }
}

/// Reads the saved value of one key of an MCP server: the server's id, its address, none for a
/// command, and the name the value is stored under.
#[cfg(any(unix, test))]
pub(super) fn server_key(
    security: &Security,
    server: &str,
    url: Option<&str>,
    kept: &str,
) -> Option<SecretString> {
    const OWNER: &str = "mcp";
    let secrets = security.secrets(None);
    let id = secrets.find(OWNER, kept).ok()??;
    let value = secrets.value(OWNER, id, &super::paste::server_host(server, url));
    secrets.release(OWNER, id);
    value.ok()
}

#[cfg(unix)]
impl crate::agents::Keys for SavedKeys {
    fn key(&self, account: u64, host: &str) -> Result<SecretString, &'static str> {
        const MISSING: &str = "agents_account_key_missing";
        const REFUSED: &str = "agents_account_key_refused";
        let secrets = self.0.secrets(None);
        let name = format!("account-{account}");
        let id = secrets
            .find(KEY_OWNER, &name)
            .map_err(|_| REFUSED)?
            .ok_or(MISSING)?;
        let value = secrets.value(KEY_OWNER, id, host).map_err(|_| REFUSED);
        secrets.release(KEY_OWNER, id);
        value
    }
}

/// `dev.crazyagent.e` and 12 hex digits of the state root's SHA-256, so two state roots
/// never share an item.
fn namespace(state_root: &Path) -> String {
    let digest = Sha256::digest(state_root.as_os_str().as_encoded_bytes());
    let mut name = String::from("dev.crazyagent.e");
    for byte in &digest[..6] {
        let _ = write!(name, "{byte:02x}");
    }
    name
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
    let unavailable = || StoreError::code("credential_store_unavailable");
    let home = std::path::PathBuf::from(std::env::var_os("HOME").ok_or_else(unavailable)?);
    if !home.is_absolute() {
        return Err(unavailable());
    }
    let keychain = kernel_security::store::macos::Keychain::in_home(namespace, &home)?;
    Ok(Arc::new(keychain))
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

#[cfg(test)]
mod tests;
