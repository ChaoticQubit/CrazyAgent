use crate::error::{SandboxError, invalid};
use crate::paths::{canonical, clean_absolute};
use kernel_common::names::ENGINE_DATABASE;
use std::path::{Path, PathBuf};

/// The engine root: the canonical folder holding the engine database, the folder whose
/// secrets a guarded sandbox keeps out of reach. Only [`EngineRoot::of_database`] makes
/// one, from the database file itself, so no other folder is ever taken for it.
///
/// ```
/// let _of = kernel_sandbox::engine_root::EngineRoot::of_database;
/// ```
///
/// ```compile_fail
/// let _root = kernel_sandbox::engine_root::EngineRoot(std::path::PathBuf::from("/tmp"));
/// ```
///
/// ```compile_fail
/// fn guard(sandbox: kernel_sandbox::profile::ProjectSandbox) {
///     let _ = sandbox.guard_engine(std::path::Path::new("/tmp"));
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineRoot(PathBuf);

impl EngineRoot {
    /// Names the engine root by its database: a regular file, not a link, named as the
    /// engine database and, on Unix, owned by this user, whose folder is a plain canonical
    /// one. Input: the database path. Output: the root, or `Invalid` for any other file.
    pub fn of_database(database: &Path) -> Result<Self, SandboxError> {
        let refused = || invalid("engine root must be named by the engine database file");
        if database.file_name() != Some(std::ffi::OsStr::new(ENGINE_DATABASE)) {
            return Err(refused());
        }
        let metadata = std::fs::symlink_metadata(database).map_err(|_| refused())?;
        #[cfg(unix)]
        let owned =
            std::os::unix::fs::MetadataExt::uid(&metadata) == rustix::process::geteuid().as_raw();
        #[cfg(not(unix))]
        let owned = true;
        if !metadata.file_type().is_file() || !owned {
            return Err(refused());
        }
        let folder = database.parent().ok_or_else(refused)?;
        let root = canonical(folder)?;
        if !clean_absolute(&root) || !root.is_dir() {
            return Err(refused());
        }
        assert!(root.join(ENGINE_DATABASE).is_file());
        Ok(Self(root))
    }

    /// The root's canonical folder. Output: the path, read only.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// Names a test fixture folder as an engine root the one way any root is named: it writes
/// an empty engine database file in the folder when none is there, then calls
/// [`EngineRoot::of_database`] on it. Input: the existing fixture folder. Output: the root,
/// or the refusal or I/O error.
#[cfg(any(test, feature = "test-support"))]
pub fn fixture_root(folder: &Path) -> Result<EngineRoot, SandboxError> {
    let database = folder.join(ENGINE_DATABASE);
    if std::fs::symlink_metadata(&database).is_err() {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&database)?;
    }
    EngineRoot::of_database(&database)
}

#[cfg(all(test, unix))]
mod tests;
