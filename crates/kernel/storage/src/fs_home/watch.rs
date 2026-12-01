use crate::StorageError;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The most folder names one watch reads.
pub const FOLDERS_MAX: usize = 512;

/// The longest wait `wait_changed` takes, in milliseconds.
pub const WAIT_MS_MAX: u32 = 30_000;

/// The longest folder name the home lists, in bytes.
pub const NAME_BYTES_MAX: usize = 255;

/// Whether a folder name is one plain path part that may be joined to the home: non-empty,
/// at most `NAME_BYTES_MAX` bytes, no `/`, `\` or NUL, no leading dot, and on Windows no
/// `:`, which would start a drive prefix that replaces the home in a join. The scan lists
/// only such names, and the engine checks a plugin's answer with the same rule. Input: the
/// name. Output: the answer.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_BYTES_MAX
        && !name.contains(['/', '\\', '\0'])
        && !name.starts_with('.')
        && (cfg!(not(windows)) || !name.contains(':'))
}

/// The folder list as the last rescan saw it.
struct Snapshot {
    folders: BTreeSet<String>,
    generation: u64,
    readable: bool,
}

/// The state the OS watch callback and the readers share.
struct Shared {
    home: PathBuf,
    state: Mutex<Snapshot>,
    changed: Condvar,
}

impl Shared {
    /// Rescans the top level of the home and publishes the result. It runs at start and
    /// after every folder event, dropped or merged events included, so a missed event never
    /// leaves a stale list. Output: none; waiters wake when the list or readability changed.
    fn rescan(&self) {
        let scanned = scan(&self.home);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let readable = scanned.is_ok();
        let folders: BTreeSet<String> = scanned.unwrap_or_default().into_iter().collect();
        if folders != state.folders || readable != state.readable {
            state.folders = folders;
            state.readable = readable;
            state.generation = state.generation.saturating_add(1);
            self.changed.notify_all();
        }
        assert!(state.folders.len() <= FOLDERS_MAX);
    }
}

/// A live watch of the projects home's top-level folders. The OS folder watch (FSEvents on
/// macOS, inotify on Linux, ReadDirectoryChangesW on Windows) wakes it; every wake rescans
/// the top level, so the list is right even when the OS drops or merges events.
pub struct HomeWatch {
    shared: Arc<Shared>,
    _watcher: RecommendedWatcher,
}

impl HomeWatch {
    /// Starts watching a projects home and scans it once. Input: the canonical home
    /// folder. Output: the running watch, or `fs_watch_failed` when the OS refuses it.
    pub fn start(home: &Path) -> Result<Self, StorageError> {
        assert!(home.is_absolute());
        let shared = Arc::new(Shared {
            home: home.to_path_buf(),
            state: Mutex::new(Snapshot {
                folders: BTreeSet::new(),
                generation: 0,
                readable: false,
            }),
            changed: Condvar::new(),
        });
        let events = shared.clone();
        let failed = || StorageError("fs_watch_failed".to_owned());
        let mut watcher = notify::recommended_watcher(move |_: notify::Result<notify::Event>| {
            events.rescan();
        })
        .map_err(|_| failed())?;
        watcher
            .watch(home, RecursiveMode::NonRecursive)
            .map_err(|_| failed())?;
        shared.rescan();
        Ok(Self {
            shared,
            _watcher: watcher,
        })
    }

    /// The canonical home folder this watch covers.
    pub fn home(&self) -> &Path {
        &self.shared.home
    }

    /// True while the home folder can be read; false once it is gone.
    pub fn watching(&self) -> bool {
        self.lock().readable
    }

    /// Rescans the home now, so a read right after a folder was made, added or removed
    /// shows it before the OS event arrives. Output: none; waiters wake when the list
    /// changed.
    pub fn refresh(&self) {
        self.shared.rescan();
    }

    /// The current top-level folder names, sorted, with the change count. Output: the
    /// generation, raised on every change, and at most `FOLDERS_MAX` names.
    pub fn folders(&self) -> (u64, Vec<String>) {
        let state = self.lock();
        (state.generation, state.folders.iter().cloned().collect())
    }

    /// Waits on the calling thread until the folder list changes after `after` or the wait
    /// ends. Input: the generation already seen and the longest wait in milliseconds, at
    /// most `WAIT_MS_MAX`. Output: the generation now, equal to `after` when nothing changed
    /// in time, or `fs_watch_invalid` for a longer wait, refused before any wait.
    pub fn wait_changed(&self, after: u64, wait_ms: u32) -> Result<u64, StorageError> {
        if wait_ms > WAIT_MS_MAX {
            return Err(StorageError("fs_watch_invalid".to_owned()));
        }
        let deadline = Instant::now() + Duration::from_millis(u64::from(wait_ms));
        let mut state = self.lock();
        while state.generation == after {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        Ok(state.generation)
    }

    /// The shared snapshot, taken even after a reader panicked while holding it.
    fn lock(&self) -> MutexGuard<'_, Snapshot> {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Lists the top-level folders of a projects home. Input: the home folder. Output: the
/// names of real, non-hidden folders with plain names, sorted and capped at `FOLDERS_MAX`,
/// or `fs_watch_unreadable`; links, files and dot folders (copies still being made among
/// them) are skipped.
pub fn scan(home: &Path) -> Result<Vec<String>, StorageError> {
    let folders: Vec<String> = list(home)?.into_iter().take(FOLDERS_MAX).collect();
    assert!(folders.len() <= FOLDERS_MAX);
    Ok(folders)
}

/// Lists every top-level folder of a projects home, for a move that must take them all.
/// Input: the home folder. Output: the sorted names `scan` would list, uncut, None when
/// there are more than `FOLDERS_MAX`, or `fs_watch_unreadable`.
pub fn scan_all(home: &Path) -> Result<Option<Vec<String>>, StorageError> {
    let folders = list(home)?;
    if folders.len() > FOLDERS_MAX {
        return Ok(None);
    }
    Ok(Some(folders.into_iter().collect()))
}

/// Reads the top level of a home. Input: the home folder. Output: every real folder whose
/// name passes `plain_name`, or `fs_watch_unreadable` when the folder cannot be read.
fn list(home: &Path) -> Result<BTreeSet<String>, StorageError> {
    let entries =
        std::fs::read_dir(home).map_err(|_| StorageError("fs_watch_unreadable".to_owned()))?;
    let mut folders = BTreeSet::new();
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !plain_name(&name) {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && !kind.is_symlink() {
            folders.insert(name);
        }
    }
    Ok(folders)
}

#[cfg(test)]
mod tests;
