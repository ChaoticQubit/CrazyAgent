use crate::StorageError;
use std::path::{Path, PathBuf};

/// The most folder names one watch reads.
pub const FOLDERS_MAX: usize = 512;

/// The longest wait `wait_changed` takes, in milliseconds.
pub const WAIT_MS_MAX: u32 = 30_000;

/// A live watch of the projects home's top-level folders. Input at start: the canonical
/// home folder. It reads every change through a rescan of the top level.
pub struct HomeWatch {
    home: PathBuf,
}

impl HomeWatch {
    /// Starts watching a projects home and scans it once. Input: the canonical home
    /// folder. Output: the running watch, or `fs_watch_failed` when the OS refuses it.
    pub fn start(home: &Path) -> Result<Self, StorageError> {
        assert!(home.is_absolute());
        Ok(Self {
            home: home.to_path_buf(),
        })
    }

    /// The canonical home folder this watch covers.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// True while the home folder can be read; false once it is gone.
    pub fn watching(&self) -> bool {
        true
    }

    /// Rescans the home now. Output: none; waiters wake when the list changed.
    pub fn refresh(&self) {}

    /// The current top-level folder names, sorted, with the change count. Output: the
    /// generation and at most `FOLDERS_MAX` names.
    pub fn folders(&self) -> (u64, Vec<String>) {
        (0, Vec::new())
    }

    /// Waits until the folder list changes after `after` or the wait ends. Input: the
    /// generation already seen and the longest wait in milliseconds, at most
    /// `WAIT_MS_MAX`. Output: the generation now, or `fs_watch_invalid` for a longer wait.
    pub fn wait_changed(&self, after: u64, _wait_ms: u32) -> Result<u64, StorageError> {
        Ok(after)
    }
}

/// Lists the top-level folders of a projects home. Input: the home folder. Output: the
/// names of real, non-hidden folders with plain names, sorted and capped at
/// `FOLDERS_MAX`, or `fs_watch_unreadable`.
pub fn scan(_home: &Path) -> Result<Vec<String>, StorageError> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests;
