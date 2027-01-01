//! The folders each launch's approved hooks are copied to. They sit in the owner's home, in
//! a place no system cleaner visits, only the owner's account's, and no agent writes there.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use kernel_processes::host_root::absolute_value;
#[cfg(windows)]
use kernel_storage::private_files;
use sha2::{Digest, Sha256};

use super::{HostLayout, hook_layout, private_folder};

/// The leaf of the folder every launch's hook folder sits in.
const HOOKS_FOLDER: &str = if cfg!(any(target_os = "macos", windows)) {
    "CrazyAgent-hooks"
} else {
    "crazyagent-hooks"
};

/// The characters a hook folder's path may hold beside letters and digits.
const PLAIN: &str = if cfg!(windows) { "\\:_-.+" } else { "/_-.+" };

/// The variable the home folder is read from, the one the state root comes from.
const HOME_VARIABLE: &str = if cfg!(windows) {
    "LOCALAPPDATA"
} else {
    "HOME"
};

/// Why a launch's hook folder is not made.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoHookFolder {
    /// The home's path holds a space or another character a shell reads.
    Path,
    /// A part is a link or no folder, or a folder is another's, shared or already there.
    Unsafe,
}

/// The folder hook folders sit in: `~/Library/CrazyAgent-hooks` on macOS and
/// `${XDG_STATE_HOME:-~/.local/state}/crazyagent-hooks` on Linux. Input: the environment
/// lookup. Output: the folder, or `layout_base_missing`.
pub(super) fn root_from(var: &impl Fn(&str) -> Option<OsString>) -> Result<PathBuf, &'static str> {
    let home = absolute_value(var, HOME_VARIABLE)?.ok_or("layout_base_missing")?;
    let base = if cfg!(target_os = "macos") {
        home.join("Library")
    } else if cfg!(windows) {
        home
    } else {
        absolute_value(var, "XDG_STATE_HOME")?.unwrap_or_else(|| home.join(".local").join("state"))
    };
    Ok(base.join(HOOKS_FOLDER))
}

/// A builder of folders only the owner's account reaches. Output: the builder.
fn owners_own() -> fs::DirBuilder {
    #[cfg(unix)]
    let builder = {
        let mut builder = fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    builder
}

/// Walks a path from the top: every part is a real folder, no link; with `make` a missing
/// part is made, only the owner's. Inputs: the path and whether to make it. Output: done,
/// or the error.
fn real_folders(path: &Path, make: bool) -> io::Result<()> {
    let builder = owners_own();
    let parts: Vec<&Path> = path.ancestors().collect();
    for part in parts.into_iter().rev() {
        match fs::symlink_metadata(part) {
            Ok(found) if found.is_dir() => {}
            Ok(_) => return Err(io::ErrorKind::InvalidInput.into()),
            Err(error) if make && error.kind() == io::ErrorKind::NotFound => {
                builder.create(part)?;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

impl HostLayout {
    /// The folder every hook folder sits in. Output: the folder.
    pub(crate) fn hooks_root(&self) -> &Path {
        &self.hooks
    }

    /// What this host's hook folders are named after, so it removes no other host's.
    fn hook_prefix(&self) -> String {
        let digest = Sha256::digest(self.state_root.as_os_str().as_encoded_bytes());
        let host: String = digest[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!("{host}-")
    }

    /// The hook folder of the run an agent home belongs to. Input: the agent home, inside
    /// its run folder. Output: the path, which may not exist, or none for a home in none.
    pub(crate) fn hook_folder(&self, agent_home: &Path) -> Option<PathBuf> {
        let run = agent_home.parent()?.file_name()?.to_str()?;
        Some(self.hooks.join(format!("{}{run}", self.hook_prefix())))
    }

    /// Whether the folder of hook folders is as the host makes it: no link in any part,
    /// owned by this user and closed to every other.
    fn hooks_sound(&self) -> bool {
        real_folders(&self.hooks, false).is_ok()
            && private_folder(&self.hooks).is_ok_and(|private| private)
    }

    /// Makes one launch's hook folder, new, only the owner's, after checking the folders it
    /// is in. Its path is written into commands as it is, so it holds nothing a shell splits
    /// or reads. Input: the agent home. Output: the folder, or why not.
    pub(crate) fn make_hook_folder(&self, agent_home: &Path) -> Result<PathBuf, NoHookFolder> {
        let folder = self.hook_folder(agent_home).ok_or(NoHookFolder::Unsafe)?;
        let plain = folder.to_str().is_some_and(|path| {
            path.chars()
                .all(|c| c.is_alphanumeric() || PLAIN.contains(c))
        });
        if !plain {
            return Err(NoHookFolder::Path);
        }
        self.new_private(&folder)?;
        Ok(folder)
    }

    /// Makes a hook folder and the folder it is in, each only the owner's. Input: the hook
    /// folder's path. Output: done, or why not.
    #[cfg(unix)]
    fn new_private(&self, folder: &Path) -> Result<(), NoHookFolder> {
        real_folders(&self.hooks, true).map_err(|_| NoHookFolder::Unsafe)?;
        if !self.hooks_sound() {
            return Err(NoHookFolder::Unsafe);
        }
        owners_own()
            .create(folder)
            .map_err(|_| NoHookFolder::Unsafe)?;
        match private_folder(folder) {
            Ok(true) => Ok(()),
            _ => Err(NoHookFolder::Unsafe),
        }
    }

    /// Makes a hook folder as a home is made, so that what is written in it takes its list and
    /// an agent's container given the folder reaches it all. Input: the hook folder's path.
    /// Output: done, or why not.
    #[cfg(windows)]
    fn new_private(&self, folder: &Path) -> Result<(), NoHookFolder> {
        private_files::make_folder(&self.hooks)
            .and_then(|()| private_files::make_home(folder))
            .map_err(|_| NoHookFolder::Unsafe)
    }

    /// Removes the hook folder of a run, when the folders it is in are as the host makes
    /// them. Input: the agent home. Output: done, or the error.
    fn remove_hook_folder(&self, agent_home: &Path) -> io::Result<()> {
        match self.hook_folder(agent_home) {
            Some(folder) if folder.symlink_metadata().is_ok() => match self.hooks_sound() {
                true => fs::remove_dir_all(folder),
                false => Err(io::Error::other("host_hooks_folder_unsafe")),
            },
            _ => Ok(()),
        }
    }

    /// The run names of this host's hook folders still there, at most `max` entries read.
    /// Input: the bound. Output: the names, none when the folder is not as the host makes it.
    pub(crate) fn hook_leftovers(&self, max: usize) -> Vec<String> {
        if !self.hooks_sound() {
            return Vec::new();
        }
        let prefix = self.hook_prefix();
        let Ok(listing) = fs::read_dir(&self.hooks) else {
            return Vec::new();
        };
        listing
            .take(max)
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter_map(|name| name.strip_prefix(&prefix).map(str::to_owned))
            .collect()
    }
}

/// Writes a run's `hooks.json`, in `hooks` below its hook folder, with the rights the hook
/// folder passes on: the owner's before the agent starts, and what the start then gives the
/// agent's container on the folder. Inputs: the hook folder, which no container has rights to
/// yet, and the file's text. Output: done, or the error.
#[cfg(windows)]
pub(crate) fn write_hooks(folder: &Path, text: &str) -> io::Result<()> {
    let into = folder.join("hooks");
    private_files::make_folder_in_home(folder, &into)?;
    private_files::fresh_in_home(folder, &into.join("hooks.json"), text.as_bytes())
}

/// Removes a run's hook folder in the recorded layout. Input: the agent home. Output: done,
/// or the error.
pub(crate) fn remove_hooks(agent_home: &Path) -> io::Result<()> {
    hook_layout()
        .ok_or_else(|| io::Error::other("host_layout_unset"))?
        .remove_hook_folder(agent_home)
}
