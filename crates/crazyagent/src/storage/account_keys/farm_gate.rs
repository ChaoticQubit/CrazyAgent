use crate::protocol::CredentialRef;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The variable only the test farm's workflow sets, opting a test build into the real
/// OS secret store.
pub const FARM_STORE_FLAG: &str = "CRAZYAGENT_FARM_REAL_STORE";

/// How many times a test build passed the gate on to the real OS store.
static STORE_OPENS: AtomicUsize = AtomicUsize::new(0);

/// Whether a test build may open the real OS secret store: only with the farm flag set to
/// `1` on a GitHub-hosted runner. Inputs: the flag and `RUNNER_ENVIRONMENT`. Output: the
/// answer.
pub fn allowed(flag: Option<&OsStr>, runner: Option<&OsStr>) -> bool {
    flag == Some(OsStr::new("1")) && runner == Some(OsStr::new("github-hosted"))
}

/// Stops a test build before it opens the real OS secret store anywhere but the farm, so
/// no test writes the owner's keychain. Output: none; panics when [`allowed`] says no.
pub fn check() {
    let flag = std::env::var_os(FARM_STORE_FLAG);
    let runner = std::env::var_os("RUNNER_ENVIRONMENT");
    assert!(
        allowed(flag.as_deref(), runner.as_deref()),
        "account_keys_real_store_refused: a test build opens the OS secret store only on the farm"
    );
    STORE_OPENS.fetch_add(1, Ordering::SeqCst);
}

/// How many times this test process passed the gate. Output: the count.
pub fn store_opens() -> usize {
    STORE_OPENS.load(Ordering::SeqCst)
}

/// Opens the account keys of an engine root through the real path, gate first. Input: the
/// engine root. Output: none.
pub fn open_keys(root: &std::path::Path) {
    drop(super::AccountKeys::open(root));
}

/// Whether the secret store of an engine root holds exactly the expected key for one
/// credential reference, read once through the real open path, gate first. Inputs: the
/// engine root, the reference and the expected key bytes. Output: the answer, false when
/// the store holds no key for it, none when the store did not open or the read failed.
pub fn stored_equals(root: &Path, credential: &CredentialRef, expected: &[u8]) -> Option<bool> {
    check();
    let keys = super::AccountKeys::open(root);
    let store = keys.store.as_ref()?;
    match store.get(&keys.item(credential).ok()?) {
        Ok(found) => Some(found.expose().as_bytes() == expected),
        Err(missing) if missing.0 == "credential_missing" => Some(false),
        Err(_) => None,
    }
}
