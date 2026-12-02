use crate::accounts::{AccountDraft, Provider, SignInMethod};
use crate::engine::bootstrap::EngineService;
use crate::engine::owner::{AccountSecret, OwnerClient, OwnerClientKind};
use crate::storage::account_keys::memory_store;
use kernel_security::error::StoreError;
use kernel_security::secret::SecretString;
use kernel_security::store::{SecretRef, Store};
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// The longest this row waits for the owner's answer: the engine's owner wait of one second
/// plus the list probe, with room for a loaded machine.
const ANSWER_WAIT: Duration = Duration::from_secs(10);

/// The longest a blocked store call waits for its release, so a row that ends early never
/// leaves the thread parked for good.
const HOLD_MAX: Duration = Duration::from_secs(60);

/// A secret store whose every read waits until the row releases it, as a keychain waiting
/// on an unlock prompt does.
#[derive(Default)]
struct HeldStore {
    released: Mutex<bool>,
    wake: Condvar,
}

impl HeldStore {
    /// Lets every waiting and later read go on. Output: none.
    fn release(&self) {
        *self
            .released
            .lock()
            .expect("the hold lock is never poisoned") = true;
        self.wake.notify_all();
    }
}

impl Store for HeldStore {
    fn put(&self, _: &str, _: &str, _: &SecretString) -> Result<SecretRef, StoreError> {
        Err(StoreError::code("credential_store_unavailable"))
    }

    fn get(&self, _: &SecretRef) -> Result<SecretString, StoreError> {
        let released = self
            .released
            .lock()
            .expect("the hold lock is never poisoned");
        let _ = self
            .wake
            .wait_timeout_while(released, HOLD_MAX, |released| !*released)
            .expect("the hold lock is never poisoned");
        Err(StoreError::code("credential_missing"))
    }

    fn delete(&self, _: &SecretRef) -> Result<(), StoreError> {
        Ok(())
    }

    fn git_credential_helper(&self, _: &SecretRef, _: &str) -> Result<String, StoreError> {
        Err(StoreError::code("credential_store_unavailable"))
    }
}

/// Starts an engine with a one second owner wait on this thread's runtime, saves one API-key
/// account, then swaps the root's store for the held one and lists the accounts. Input: the
/// held store. Output: whether the list came back refused.
async fn list_while_the_store_is_held(held: Arc<HeldStore>) -> bool {
    let root = tempfile::Builder::new()
        .prefix("ca-hold-")
        .tempdir_in(std::fs::canonicalize("/tmp").unwrap())
        .unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let global = root.path().join("global.toml");
    std::fs::write(&global, "version = 1\ntimeout_ms = 1000\n").unwrap();
    std::fs::set_permissions(&global, std::fs::Permissions::from_mode(0o600)).unwrap();
    let (_stop, stopped) = tokio::sync::watch::channel(false);
    let _service = EngineService::start_with_settings_sources(
        root.path(),
        "e.sock",
        &global,
        &root.path().join("project.toml"),
        &stopped,
    )
    .await
    .unwrap();
    let owner = OwnerClient::discover(root.path(), OwnerClientKind::Tui, Duration::from_secs(5))
        .await
        .unwrap()
        .0;
    owner
        .add_account(
            AccountDraft {
                provider: Provider::Openrouter,
                method: SignInMethod::ApiKey,
                name: "Held".into(),
                url: None,
                model: Some("openai/gpt-4o".into()),
            },
            Some(AccountSecret::new(b"sk-or-held-placeholder".to_vec()).unwrap()),
        )
        .await
        .unwrap();
    let namespace = crate::github::namespace(&std::fs::canonicalize(root.path()).unwrap());
    memory_store::set_store(&namespace, held);
    owner.list_accounts(None, 10).await.is_err()
}

/// An account list whose key read waits on a blocked secret store is still answered, refused,
/// within the owner's time limit: the store work runs off the async worker, so the action
/// timer fires. The engine and client share one current-thread runtime on their own thread,
/// so a worker the store holds shows here as no answer at all.
#[test]
fn an_account_action_times_out_while_the_secret_store_blocks() {
    let held = Arc::new(HeldStore::default());
    let store = held.clone();
    let (done, answered) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let refused = runtime.block_on(list_while_the_store_is_held(store));
        let _ = done.send(refused);
    });
    let answer = answered.recv_timeout(ANSWER_WAIT);
    held.release();
    assert_eq!(
        answer.map_err(|_| "no answer while the secret store blocked"),
        Ok(true)
    );
}
