use super::{OwnerError, failure, io};
#[cfg(unix)]
use rustix::fs::{Mode, OFlags};
use std::fs::File;
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

/// The identity of a file or folder: its device and inode on Unix, its volume serial
/// number and 64-bit file id on Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    device: u64,
    inode: u64,
}

impl Identity {
    /// The identity of a file's metadata on Unix. Input: the metadata. Output: its device
    /// and inode.
    #[cfg(unix)]
    pub fn of(m: &std::fs::Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
        }
    }

    /// The identity of an open file or folder: its device and inode on Unix, its volume
    /// serial number and 64-bit file id on Windows, where an id that needs 128 bits is
    /// refused. Input: the handle. Output: the identity, or the I/O error.
    pub fn of_file(file: &File) -> Result<Self, OwnerError> {
        #[cfg(unix)]
        let identity = Self::of(&file.metadata().map_err(io)?);
        #[cfg(windows)]
        let identity = {
            let (device, inode) = crazyagent_win_sandbox::private::identity(file).map_err(io)?;
            Self { device, inode }
        };
        Ok(identity)
    }
}

/// Whether `name` is one plain entry of a folder: not empty, no separator, drive colon or
/// parent step, so joining it to a held root never leaves that root. Input: the name.
/// Output: the answer.
#[cfg(windows)]
pub fn plain_entry(name: &str) -> bool {
    !name.is_empty() && !name.contains(['\\', '/', ':']) && name != "." && name != ".."
}

/// Maps a private-object error to an owner refusal: a judge refusal (`PermissionDenied`)
/// becomes `code`, any other error stays the I/O error it is. Inputs: the error and the
/// refusal code. Output: the owner error.
#[cfg(windows)]
pub fn private_refusal(error: std::io::Error, code: &str) -> OwnerError {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        failure(code)
    } else {
        io(error)
    }
}

/// A held private folder of the owner's runtime: its canonical path, the open folder and
/// the identity it had when opened. The fields are read by the engine's own folder steps;
/// only [`KeyRoot::open`] and [`KeyRoot::try_clone`] make one.
#[non_exhaustive]
pub struct KeyRoot {
    pub path: PathBuf,
    pub directory: File,
    pub identity: Identity,
}

impl KeyRoot {
    /// Opens an owner root on Windows. The path is put in its one plain spelling and must
    /// stay plain; the existing folder is held so it cannot be renamed, and its real place
    /// must be `\\?\` plus that path, ordinal, so a junction, link, short name or other case
    /// anywhere on it fails. Input: the root path. Output: the held root, or the refusal.
    #[cfg(windows)]
    pub fn open(path: &Path) -> Result<Self, OwnerError> {
        use crazyagent_win_sandbox::private;
        use std::os::windows::ffi::OsStrExt;
        let path = kernel_sandbox::paths::one_spelling(path.to_path_buf());
        if !path
            .to_str()
            .is_some_and(kernel_sandbox::paths::windows_clean_text)
        {
            return Err(failure("owner_root_requires_canonical_trusted_path"));
        }
        let directory = private::open_dir(&path)
            .map_err(|e| private_refusal(e, "owner_root_requires_private_owner_directory"))?;
        let spelled: Vec<u16> = std::ffi::OsStr::new(r"\\?\")
            .encode_wide()
            .chain(path.as_os_str().encode_wide())
            .collect();
        if private::place(&directory).map_err(io)? != spelled {
            return Err(failure("owner_root_requires_canonical_trusted_path"));
        }
        let root = Self {
            path,
            identity: Identity::of_file(&directory)?,
            directory,
        };
        root.verify()?;
        Ok(root)
    }

    /// Opens an owner root on Unix: an absolute canonical path naming a folder of this user
    /// with mode 0700, held open without following a link. Input: the root path. Output: the
    /// held root, or the refusal.
    #[cfg(unix)]
    pub fn open(path: &Path) -> Result<Self, OwnerError> {
        if !path.is_absolute() || std::fs::canonicalize(path).map_err(io)? != path {
            return Err(failure("owner_root_requires_canonical_trusted_path"));
        }
        let directory = File::from(
            rustix::fs::open(
                path,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(io)?,
        );
        let m = directory.metadata().map_err(io)?;
        if !m.is_dir()
            || m.uid() != rustix::process::getuid().as_raw()
            || m.mode() & 0o7777 != 0o700
        {
            return Err(failure("owner_root_requires_private_owner_directory"));
        }
        let root = Self {
            path: path.to_path_buf(),
            directory,
            identity: Identity::of(&m),
        };
        root.verify()?;
        Ok(root)
    }

    /// The canonical path the root was opened at. Output: the path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The held folder, open since the root was opened. Output: the folder.
    pub fn directory(&self) -> &File {
        &self.directory
    }

    /// The folder's identity when the root was opened. Output: the identity.
    pub fn identity(&self) -> Identity {
        self.identity
    }

    /// A second holder of the same root, holding its own handle of the same folder, for a
    /// start's rollback. Output: the root, or the I/O error.
    pub fn try_clone(&self) -> Result<Self, OwnerError> {
        Ok(Self {
            path: self.path.clone(),
            directory: self.directory.try_clone().map_err(io)?,
            identity: self.identity,
        })
    }

    /// Confirms on Windows that the root is still the folder opened: the held handle is
    /// still private, and the folder at the path, reopened without creating it, is private
    /// and has the file id recorded at open. Input: the root. Output: Ok, or
    /// `owner_root_replaced_or_unsafe`.
    #[cfg(windows)]
    pub fn verify(&self) -> Result<(), OwnerError> {
        use crazyagent_win_sandbox::private;
        let replaced = "owner_root_replaced_or_unsafe";
        private::check(&self.directory).map_err(|e| private_refusal(e, replaced))?;
        let again = private::open_dir(&self.path).map_err(|e| private_refusal(e, replaced))?;
        if Identity::of_file(&again)? != self.identity {
            return Err(failure(replaced));
        }
        Ok(())
    }

    /// Confirms on Unix that the path still names the folder opened, of this user with mode
    /// 0700. Input: the root. Output: Ok, or `owner_root_replaced_or_unsafe`.
    #[cfg(unix)]
    pub fn verify(&self) -> Result<(), OwnerError> {
        let m = std::fs::symlink_metadata(&self.path).map_err(io)?;
        if !m.is_dir()
            || Identity::of(&m) != self.identity
            || m.uid() != rustix::process::getuid().as_raw()
            || m.mode() & 0o7777 != 0o700
        {
            return Err(failure("owner_root_replaced_or_unsafe"));
        }
        Ok(())
    }

    /// Opens a capability file in this root on Windows, never following a link: a create
    /// makes it private and labelled, with a handle that can later delete it; an open reads
    /// it, sharing delete with the engine's handle. `verify_key` then checks the entry is
    /// this handle. Inputs: one plain file name and whether to create. Output: the open
    /// file, or the refusal or I/O error.
    #[cfg(windows)]
    pub fn open_key(&self, name: &str, create: bool) -> Result<File, OwnerError> {
        use crazyagent_win_sandbox::private;
        assert!(plain_entry(name));
        self.verify()?;
        let path = self.path.join(name);
        let opened = if create {
            private::secret_file_deletable(&path)
        } else {
            private::read_secret(&path)
        };
        opened.map_err(|e| private_refusal(e, "owner_capability_replaced_or_unsafe"))
    }

    /// Requires on Windows that an open file in this root is the private, labelled entry
    /// `name` names: a private local file with one link and no reparse point, carrying the
    /// secret file label, whose real place is this root's place plus `\` and the name.
    /// Inputs: the name, the file and the refusal code. Output: Ok, or the refusal.
    #[cfg(windows)]
    pub fn held_entry(&self, name: &str, file: &File, code: &str) -> Result<(), OwnerError> {
        use crazyagent_win_sandbox::{dacl, private};
        use std::os::windows::ffi::OsStrExt;
        assert!(plain_entry(name));
        if !file.metadata().map_err(io)?.is_file() {
            return Err(failure(code));
        }
        private::check(file).map_err(|e| private_refusal(e, code))?;
        let wanted = dacl::label(&private::secret_file_label()).map_err(|_| failure(code))?;
        let held = match private::facts(file).map_err(io)?.label {
            Some(sacl) => dacl::label(&sacl).map_err(|_| failure(code))?,
            None => None,
        };
        if wanted.is_none() || held != wanted {
            return Err(failure(code));
        }
        let mut expected = private::place(&self.directory).map_err(io)?;
        expected.push(u16::from(b'\\'));
        expected.extend(std::ffi::OsStr::new(name).encode_wide());
        if private::place(file).map_err(io)? != expected {
            return Err(failure(code));
        }
        Ok(())
    }

    /// Opens a capability file in this root on Unix, relative to the held folder and never
    /// following a link: a create makes it new with mode 0600, an open reads it. Inputs: one
    /// file name and whether to create. Output: the open file, or the refusal or I/O error.
    #[cfg(unix)]
    pub fn open_key(&self, name: &str, create: bool) -> Result<File, OwnerError> {
        self.verify()?;
        let flags = if create {
            OFlags::RDWR | OFlags::CREATE | OFlags::EXCL
        } else {
            OFlags::RDONLY
        };
        let f = File::from(
            rustix::fs::openat(
                &self.directory,
                name,
                flags | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(io)?,
        );
        Ok(f)
    }

    /// Confirms on Windows that a capability file is still the one recorded: the root
    /// verifies, the handle has the file id recorded at create, it holds exactly 32 bytes,
    /// and `held_entry` passes. Inputs: the name, the open file and the recorded identity.
    /// Output: Ok, or `owner_capability_replaced_or_unsafe`.
    #[cfg(windows)]
    pub fn verify_key(&self, name: &str, file: &File, id: Identity) -> Result<(), OwnerError> {
        let refused = "owner_capability_replaced_or_unsafe";
        self.verify()?;
        if Identity::of_file(file)? != id || file.metadata().map_err(io)?.len() != 32 {
            return Err(failure(refused));
        }
        self.held_entry(name, file, refused)
    }

    /// Confirms on Unix that a capability file is still the one recorded: the root verifies,
    /// and the open file is a file of this user with mode 0600, one link and 32 bytes, whose
    /// identity is the recorded one and is the entry the name names now. Inputs: the name,
    /// the open file and the recorded identity. Output: Ok, or
    /// `owner_capability_replaced_or_unsafe`.
    #[cfg(unix)]
    pub fn verify_key(&self, name: &str, file: &File, id: Identity) -> Result<(), OwnerError> {
        self.verify()?;
        let m = file.metadata().map_err(io)?;
        let p = rustix::fs::statat(&self.directory, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
            .map_err(io)?;
        if !m.is_file()
            || Identity::of(&m) != id
            || m.uid() != rustix::process::getuid().as_raw()
            || m.mode() & 0o7777 != 0o600
            || m.nlink() != 1
            || m.len() != 32
            || p.st_ino != m.ino()
            || p.st_dev as u64 != m.dev()
        {
            return Err(failure("owner_capability_replaced_or_unsafe"));
        }
        Ok(())
    }

    /// Deletes a file this root made on Windows through its held handle, never by path, and
    /// only while the handle has the recorded file id and the name still names it; the name
    /// goes when the handle closes. A socket has no file on Windows. Inputs: the name, the
    /// recorded identity, the socket flag and the held handle. Output: Ok,
    /// `owner_socket_unavailable`, or `owner_cleanup_replaced_artifact_preserved`.
    #[cfg(windows)]
    pub fn unlink_owned(
        &self,
        name: &str,
        id: Identity,
        socket: bool,
        held: Option<&File>,
    ) -> Result<(), OwnerError> {
        let preserved = "owner_cleanup_replaced_artifact_preserved";
        if socket {
            return Err(failure("owner_socket_unavailable"));
        }
        self.verify()?;
        let Some(file) = held else {
            return Err(failure(preserved));
        };
        if Identity::of_file(file)? != id {
            return Err(failure(preserved));
        }
        self.held_entry(name, file, preserved)?;
        crazyagent_win_sandbox::private::delete(file).map_err(io)
    }

    /// Unlinks an artifact this root made, relative to the held folder, only while the name
    /// still holds the recorded identity, owner, mode and one link. Inputs: the name, the
    /// identity, whether it is a socket, and the artifact's held handle, which Unix does not
    /// need (Windows deletes through it). Output: Ok, or the preserved-artifact refusal.
    #[cfg(unix)]
    pub fn unlink_owned(
        &self,
        name: &str,
        id: Identity,
        socket: bool,
        _held: Option<&File>,
    ) -> Result<(), OwnerError> {
        self.verify()?;
        let m = std::fs::symlink_metadata(self.path.join(name)).map_err(io)?;
        if Identity::of(&m) != id
            || (socket && !m.file_type().is_socket())
            || (!socket && !m.is_file())
            || m.uid() != rustix::process::getuid().as_raw()
            || m.mode() & 0o7777 != 0o600
            || m.nlink() != 1
        {
            return Err(failure("owner_cleanup_replaced_artifact_preserved"));
        }
        rustix::fs::unlinkat(&self.directory, name, rustix::fs::AtFlags::empty()).map_err(io)
    }

    /// Writes this root's entries to disk after a create, rename or delete in it: Unix
    /// flushes the held folder, Windows reopens it for writing, since the held handle only
    /// lists it. Input: the root. Output: Ok, or the I/O error.
    pub fn sync(&self) -> Result<(), OwnerError> {
        #[cfg(unix)]
        let synced = self.directory.sync_all();
        #[cfg(windows)]
        let synced = crazyagent_win_sandbox::private::sync_folder(&self.path);
        synced.map_err(io)
    }
}
