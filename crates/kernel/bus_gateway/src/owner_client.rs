mod key_root;
pub mod packet;

pub use key_root::{Identity, KeyRoot};
#[cfg(windows)]
pub use key_root::{plain_entry, private_refusal};

use kernel_common::file_ext::FileExt;
use packet::{OwnerToken, owner_token};
use std::path::Path;

/// The two owner capability files of an owner generation, one per owner client kind: the
/// terminal's and the desktop app's. The kernel engine secret list names each, so no agent
/// profile built on it reads them.
pub const KEYS: [&str; 2] = ["owner-tui.cap", "owner-desktop.cap"];

/// An owner check refusal or I/O failure, carrying the same code text the engine reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerError(pub String);

/// The refusal with a fixed code. Input: the code. Output: the error.
pub fn failure(code: &str) -> OwnerError {
    OwnerError(code.into())
}

/// An I/O or platform failure, kept as its text. Input: the error. Output: the owner error.
pub fn io(error: impl std::fmt::Display) -> OwnerError {
    OwnerError(error.to_string())
}

/// Opens an owner root as the host does: the path canonicalized first, then held. Input: the
/// state root. Output: the held root.
///
/// # Errors
///
/// `owner_root_requires_canonical_trusted_path` when the path has no trusted canonical form,
/// and what [`KeyRoot::open`] refuses.
pub fn open_root(path: &Path) -> Result<KeyRoot, OwnerError> {
    let canonical = kernel_sandbox::paths::canonical(path)
        .map_err(|_| failure("owner_root_requires_canonical_trusted_path"))?;
    KeyRoot::open(&canonical)
}

/// Reads one slot's capability from a generation folder, as an owner client attaching to
/// its engine: the file must be the private one the engine made before and after the read.
/// Inputs: the root and the slot. Output: the token, or the refusal or I/O error.
pub fn read_capability(root: &KeyRoot, index: usize) -> Result<OwnerToken, OwnerError> {
    assert!(index < KEYS.len());
    let file = root.open_key(KEYS[index], false)?;
    let identity = Identity::of_file(&file)?;
    root.verify_key(KEYS[index], &file, identity)?;
    let mut token = owner_token();
    file.read_exact_at(&mut **token, 0).map_err(io)?;
    root.verify_key(KEYS[index], &file, identity)?;
    Ok(token)
}

#[cfg(all(test, windows))]
mod key_windows_tests;
#[cfg(all(test, unix))]
#[path = "owner_client_tests.rs"]
mod tests;
