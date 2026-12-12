use super::{ACCOUNT_KEYS, key_saved_in};
use crate::engine::EngineError;
use crate::protocol::CredentialRef;
use crate::storage::account_keys::AccountKeys;

/// Tells whether an account key is saved in the store or as a key file, never reading it.
/// Inputs: the account keys and the credential reference. Output: whether either holds it,
/// or the failure.
///
/// # Errors
///
/// The store's failure, or the key folder's refusal.
pub(crate) fn key_present(
    keys: &AccountKeys,
    credential: &CredentialRef,
) -> Result<bool, EngineError> {
    match &keys.store {
        Some(store) if store.exists(&keys.item(credential)?)? => Ok(true),
        _ => key_saved_in(&keys.root, ACCOUNT_KEYS, credential),
    }
}
