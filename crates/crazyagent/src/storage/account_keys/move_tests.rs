use super::memory_store::MemoryStore;
use super::{ACCOUNT_KEY_BYTES_MAX, AccountKeys, Moved, same_key};
use crate::protocol::CredentialRef;
use crate::storage::accounts::{ACCOUNT_KEYS, fail_next_sync, replace_key_in};
use kernel_security::error::StoreError;
use kernel_security::secret::SecretString;
use kernel_security::store::{SecretRef, Store};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const NAMESPACE: &str = "dev.crazyagent.e0123456789ab";
const MARKER: &str = "sk-marker-c2-7a6b5c4d3e2f10918273";
const NAME: &str = "anthropic-key-0123456789abcdef0123";

/// A store step a row makes fail once.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fail {
    Put,
    Get,
    GetOther,
    Delete,
}

/// An in-memory store whose steps a row makes fail once each, so every move step meets its
/// own failure without a process-wide switch.
#[derive(Default)]
struct SwitchStore {
    inner: MemoryStore,
    fails: Mutex<BTreeSet<Fail>>,
}

impl SwitchStore {
    /// Makes one store step fail the next time it runs. Input: the step. Output: none.
    fn fail(&self, step: Fail) {
        self.fails.lock().unwrap().insert(step);
    }

    /// Whether a step was asked to fail, which clears the ask. Input: the step. Output: true
    /// once per [`SwitchStore::fail`].
    fn fires(&self, step: Fail) -> bool {
        self.fails.lock().unwrap().remove(&step)
    }

    /// The bytes of every item the store holds. Output: them, in reference order.
    fn held(&self) -> Vec<Vec<u8>> {
        self.inner.items.lock().unwrap().values().cloned().collect()
    }
}

impl Store for SwitchStore {
    fn put(
        &self,
        service: &str,
        account: &str,
        secret: &SecretString,
    ) -> Result<SecretRef, StoreError> {
        if self.fires(Fail::Put) {
            return Err(StoreError::code("credential_store_unavailable"));
        }
        self.inner.put(service, account, secret)
    }

    fn get(&self, found: &SecretRef) -> Result<SecretString, StoreError> {
        let key = self.inner.get(found)?;
        if self.fires(Fail::Get) {
            return Err(StoreError::code("credential_store_unavailable"));
        }
        if self.fires(Fail::GetOther) {
            let mut other = key.expose().as_bytes().to_vec();
            let last = other.len() - 1;
            other[last] = if other[last] == b'x' { b'y' } else { b'x' };
            return SecretString::stored(other);
        }
        Ok(key)
    }

    fn delete(&self, found: &SecretRef) -> Result<(), StoreError> {
        if self.fires(Fail::Delete) {
            return Err(StoreError::code("credential_store_unavailable"));
        }
        self.inner.delete(found)
    }

    fn git_credential_helper(
        &self,
        _found: &SecretRef,
        _username: &str,
    ) -> Result<String, StoreError> {
        Err(StoreError::code("credential_store_unavailable"))
    }
}

/// Account keys of a fresh engine root over a fresh switch store. Output: the root, the
/// store and the keys.
fn fresh() -> (tempfile::TempDir, Arc<SwitchStore>, AccountKeys) {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(SwitchStore::default());
    let keys = AccountKeys::with_store(root.path(), store.clone(), NAMESPACE);
    (root, store, keys)
}

/// Writes one owner-only key file through the engine's own key writer of this platform, as
/// 2.4.4 saved it. Inputs: the engine root, the key name and the key bytes. Output: the
/// file's path.
fn plant(root: &Path, name: &str, key: &[u8]) -> PathBuf {
    let credential = CredentialRef::new(name).unwrap();
    replace_key_in(root, ACCOUNT_KEYS, &credential, key.to_vec()).unwrap();
    let file = root.join(ACCOUNT_KEYS).join(name);
    assert!(file.is_file());
    file
}

/// Whether the store holds exactly one item, equal to the marker key. Input: the store.
/// Output: true or false, never the bytes.
fn one_marker_item(store: &SwitchStore) -> bool {
    let held = store.held();
    held.len() == 1 && held[0] == MARKER.as_bytes()
}

/// Whether some line the move logged names a code. Inputs: the move's result and the code.
/// Output: true or false.
fn logged(moved: &Moved, code: &str) -> bool {
    moved.lines.iter().any(|line| line.starts_with(code))
}

#[cfg(unix)]
#[test]
fn a_key_file_another_user_could_read_stays_and_no_item_is_made() {
    use std::os::unix::fs::PermissionsExt;
    let (root, store, keys) = fresh();
    let file = plant(root.path(), NAME, MARKER.as_bytes());
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let moved = keys.move_files();
    assert!(file.is_file());
    assert!(store.held().is_empty());
    assert_eq!((moved.moved, moved.kept), (0, 1));
    assert!(logged(&moved, "account_key_store_unsafe"));
}

#[test]
fn a_key_file_over_1024_bytes_stays_unread_and_is_noted_too_large() {
    let (root, store, keys) = fresh();
    let file = plant(root.path(), NAME, &vec![b'k'; ACCOUNT_KEY_BYTES_MAX + 1]);
    let moved = keys.move_files();
    assert!(file.is_file());
    assert!(store.held().is_empty());
    assert_eq!((moved.moved, moved.kept), (0, 1));
    assert!(logged(&moved, "account_key_too_large"));
}

#[test]
fn a_legacy_reference_with_capitals_moves_under_its_41_byte_name() {
    #[cfg(unix)]
    let names = ["Legacy.Key-REF", "Legacy:Key.REF"];
    #[cfg(not(unix))]
    let names = ["Legacy.Key-REF"];
    for name in names {
        let (root, store, keys) = fresh();
        let file = plant(root.path(), name, MARKER.as_bytes());
        let moved = keys.move_files();
        assert!(!file.exists());
        assert!(one_marker_item(&store), "the legacy key moved whole");
        assert_eq!((moved.moved, moved.kept), (1, 0));
        let read = keys
            .get(&CredentialRef::new(name).unwrap())
            .unwrap()
            .unwrap();
        assert!(
            read.expose() == MARKER,
            "the moved key reads back by its reference"
        );
    }
}

#[test]
fn a_put_the_store_refuses_keeps_the_file_and_leaves_no_item() {
    let (root, store, keys) = fresh();
    let file = plant(root.path(), NAME, MARKER.as_bytes());
    store.fail(Fail::Put);
    let moved = keys.move_files();
    assert!(file.is_file());
    assert!(store.held().is_empty());
    assert_eq!((moved.moved, moved.kept), (0, 1));
    assert!(logged(&moved, "credential_store_unavailable"));
}

#[test]
fn a_read_back_the_store_refuses_keeps_the_file_and_the_item_for_the_next_open() {
    let (root, store, keys) = fresh();
    let file = plant(root.path(), NAME, MARKER.as_bytes());
    store.fail(Fail::Get);
    let moved = keys.move_files();
    assert!(file.is_file());
    assert!(one_marker_item(&store), "the item stays for the next open");
    assert_eq!((moved.moved, moved.kept), (0, 1));
    assert!(logged(&moved, "credential_store_unavailable"));

    let again = keys.move_files();
    assert!(!file.exists());
    assert!(one_marker_item(&store), "the next open moves it");
    assert_eq!((again.moved, again.kept), (1, 0));
}

#[test]
fn a_read_back_that_differs_deletes_the_item_and_keeps_the_file() {
    for delete_fails in [false, true] {
        let (root, store, keys) = fresh();
        let file = plant(root.path(), NAME, MARKER.as_bytes());
        store.fail(Fail::GetOther);
        if delete_fails {
            store.fail(Fail::Delete);
        }
        let moved = keys.move_files();
        assert!(file.is_file());
        assert_eq!(store.held().len(), usize::from(delete_fails));
        assert_eq!((moved.moved, moved.kept), (0, 1));
        assert!(logged(&moved, "account_key_move_mismatch"));

        let again = keys.move_files();
        assert!(!file.exists());
        assert!(
            one_marker_item(&store),
            "the next open's put replaces the item"
        );
        assert_eq!((again.moved, again.kept), (1, 0));
    }
}

#[test]
fn a_folder_sync_that_fails_after_the_remove_moves_again_at_the_next_open() {
    let (root, store, keys) = fresh();
    let file = plant(root.path(), NAME, MARKER.as_bytes());
    fail_next_sync();
    let moved = keys.move_files();
    assert!(
        one_marker_item(&store),
        "the item stays once the file is gone"
    );
    assert_eq!((moved.moved, moved.kept), (0, 1));
    assert!(logged(&moved, "account_key_store_unavailable"));

    let again = keys.move_files();
    assert!(!file.exists());
    assert!(one_marker_item(&store));
    assert!(again.lines.is_empty());
}

#[test]
fn two_sweeps_after_a_crash_between_steps_end_with_no_file_and_one_equal_item() {
    let credential = CredentialRef::new(NAME).unwrap();
    let key = SecretString::new(MARKER.as_bytes().to_vec()).unwrap();
    for file_left in [true, false] {
        let (root, store, keys) = fresh();
        let file = plant(root.path(), NAME, MARKER.as_bytes());
        keys.put(&credential, &key).unwrap();
        if !file_left {
            std::fs::remove_file(&file).unwrap();
        }
        let first = keys.move_files();
        let second = keys.move_files();
        assert!(!file.exists());
        assert!(one_marker_item(&store), "one item equal to the old key");
        assert_eq!(first.moved, usize::from(file_left));
        assert_eq!((second.moved, second.kept), (0, 0));
    }
}

#[test]
fn a_store_that_did_not_open_moves_nothing_and_keeps_every_key_file() {
    let root = tempfile::tempdir().unwrap();
    let file = plant(root.path(), NAME, MARKER.as_bytes());
    let keys = AccountKeys::without_store(root.path(), NAMESPACE);
    let moved = keys.move_files();
    assert!(file.is_file());
    assert_eq!((moved.moved, moved.kept), (0, 1));
    assert_eq!(moved.lines.len(), 1);
    assert!(logged(&moved, "credential_store_unavailable"));
}

#[test]
fn no_line_the_move_logs_carries_a_byte_of_a_moved_key() {
    let (root, store, keys) = fresh();
    plant(root.path(), NAME, MARKER.as_bytes());
    plant(
        root.path(),
        "openai-key-too-large",
        &[MARKER.as_bytes(), &vec![b'k'; ACCOUNT_KEY_BYTES_MAX]].concat(),
    );
    store.fail(Fail::GetOther);
    let first = keys.move_files();
    fail_next_sync();
    let second = keys.move_files();
    let third = keys.move_files();
    let lines: Vec<&String> = [&first, &second, &third]
        .iter()
        .flat_map(|moved| moved.lines.iter())
        .collect();
    assert!(lines.len() >= 3);
    assert!(lines.iter().all(|line| !line.contains(MARKER)));
    assert!(lines.iter().all(|line| !line.contains("sk-marker")));
}

#[test]
fn the_engine_open_moves_unnoted_key_files_and_leaves_noted_ones_nowhere() {
    use crate::storage::trash::{ACCOUNT_KEY, put, sweep_at_start};
    let root = tempfile::tempdir().unwrap();
    let connection = rusqlite::Connection::open(root.path().join("engine.db")).unwrap();
    crate::storage::initialize_schema(&connection).unwrap();
    crate::storage::plugins::initialize(&connection).unwrap();
    crate::storage::accounts::initialize(&connection).unwrap();
    crate::storage::setup::initialize(&connection).unwrap();
    crate::storage::trash::initialize(&connection).unwrap();
    let kept = plant(root.path(), NAME, MARKER.as_bytes());
    let removed = plant(root.path(), "openai-key-removed", MARKER.as_bytes());
    put(&connection, ACCOUNT_KEY, "openai-key-removed").unwrap();

    sweep_at_start(&connection, None).unwrap();
    assert!(!kept.exists());
    assert!(!removed.exists());
    let keys = AccountKeys::open(root.path());
    assert!(
        keys.get(&CredentialRef::new(NAME).unwrap())
            .unwrap()
            .is_some_and(|key| key.expose() == MARKER),
        "the unnoted key moved to the store"
    );
    assert!(
        keys.get(&CredentialRef::new("openai-key-removed").unwrap())
            .unwrap()
            .is_none(),
        "the noted key is in neither place"
    );
}

#[test]
fn a_key_compare_is_equal_only_for_the_same_bytes() {
    let key = |text: &str| SecretString::new(text.as_bytes().to_vec()).unwrap();
    assert!(same_key(&key(MARKER), &key(MARKER)));
    let mut other = MARKER.as_bytes().to_vec();
    let last = other.len() - 1;
    other[last] ^= 1;
    assert!(!same_key(&key(MARKER), &SecretString::new(other).unwrap()));
    assert!(!same_key(&key(MARKER), &key(&MARKER[..MARKER.len() - 1])));
}

#[test]
fn a_stale_key_file_never_overwrites_a_newer_key_in_the_store() {
    let credential = CredentialRef::new(NAME).unwrap();
    let newer = SecretString::new(b"sk-newer-key-in-the-store-0001".to_vec()).unwrap();
    let (root, store, keys) = fresh();
    let file = plant(root.path(), NAME, MARKER.as_bytes());
    keys.put(&credential, &newer).unwrap();
    let moved = keys.move_files();
    assert!(file.is_file());
    assert_eq!((moved.moved, moved.kept), (0, 1));
    assert!(logged(&moved, "account_key_move_conflict"));
    assert!(
        keys.get(&credential).unwrap().unwrap().expose() == newer.expose(),
        "the store keeps the newer key"
    );
    assert_eq!(store.held().len(), 1);

    let (root, store, keys) = fresh();
    let file = plant(root.path(), NAME, MARKER.as_bytes());
    keys.put(&credential, &marker_key()).unwrap();
    let moved = keys.move_files();
    assert!(!file.exists());
    assert_eq!((moved.moved, moved.kept), (1, 0));
    assert!(one_marker_item(&store), "the equal item stays as it was");

    let (root, store, keys) = fresh();
    let file = plant(root.path(), NAME, MARKER.as_bytes());
    keys.put(&credential, &marker_key()).unwrap();
    store.fail(Fail::Get);
    let moved = keys.move_files();
    assert!(file.is_file());
    assert_eq!((moved.moved, moved.kept), (0, 1));
    assert!(logged(&moved, "credential_store_unavailable"));
    assert!(
        one_marker_item(&store),
        "a refused read leaves the item as it was"
    );
}

/// The marker key as a secret. Output: the key.
fn marker_key() -> SecretString {
    SecretString::new(MARKER.as_bytes().to_vec()).unwrap()
}
