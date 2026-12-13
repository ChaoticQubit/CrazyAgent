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
pub struct EngineRoot {
    path: PathBuf,
    #[cfg(unix)]
    identity: (u64, u64),
}

/// Why a root is refused: its database is no engine database, or its folder is not, or is no
/// longer, the folder it was named for.
const REFUSED: &str = "engine root must be named by the engine database file";

impl EngineRoot {
    /// Names the engine root by its database: a regular file, not a link, named as the
    /// engine database and, on Unix, owned by this user, whose folder is a plain canonical
    /// one. Input: the database path. Output: the root, or `Invalid` for any other file.
    pub fn of_database(database: &Path) -> Result<Self, SandboxError> {
        let refused = || invalid(REFUSED);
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
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            let folder = std::fs::symlink_metadata(&root).map_err(|_| refused())?;
            if !folder.file_type().is_dir() {
                return Err(refused());
            }
            (folder.dev(), folder.ino())
        };
        Ok(Self {
            path: root,
            #[cfg(unix)]
            identity,
        })
    }

    /// The root's canonical folder. Output: the path, read only.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Checks the root's path still names the folder it was named for: canonical, a real
    /// folder and not a link, and on Unix the same device and inode. Input: the root.
    /// Output: unit, or `Invalid` with the root's refusal for a folder renamed, swapped or
    /// replaced since.
    pub fn verify(&self) -> Result<(), SandboxError> {
        let refused = || invalid(REFUSED);
        let folder = std::fs::symlink_metadata(&self.path).map_err(|_| refused())?;
        if !folder.file_type().is_dir() || canonical(&self.path).ok().as_ref() != Some(&self.path) {
            return Err(refused());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (folder.dev(), folder.ino()) != self.identity {
                return Err(refused());
            }
        }
        Ok(())
    }

    /// Opens the root's folder for writes relative to it, never following a link, and checks
    /// the open folder is the one the root was named for. Input: the root. Output: the
    /// folder handle, or `Invalid` with the root's refusal.
    #[cfg(unix)]
    pub fn open(&self) -> Result<std::os::fd::OwnedFd, SandboxError> {
        use rustix::fs::{Mode, OFlags};
        let refused = || invalid(REFUSED);
        let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::RDONLY | OFlags::CLOEXEC;
        let folder = rustix::fs::open(&self.path, flags, Mode::empty()).map_err(|_| refused())?;
        let stat = rustix::fs::fstat(&folder).map_err(|_| refused())?;
        if (stat.st_dev as u64, stat.st_ino as u64) != self.identity {
            return Err(refused());
        }
        Ok(folder)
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
