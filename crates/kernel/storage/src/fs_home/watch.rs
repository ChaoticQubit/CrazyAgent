use crate::StorageError;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The most folder names one watch reads.
pub const FOLDERS_MAX: usize = 512;

/// The age past which a saved list is read from the disk again before it is given out: the OS
/// can report a folder minutes late, or never, while other programs change many files.
const LOOK_AGAIN: Duration = Duration::from_secs(2);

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
    looked: Instant,
}

/// The state the OS watch callback and the readers share.
struct Shared {
    home: PathBuf,
    state: Mutex<Snapshot>,
}

impl Shared {
    /// Rescans the top level of the home and publishes the result. It runs at start and
    /// after every folder event, dropped or merged events included, access reports apart, so a missed event never
    /// leaves a stale list. Output: none; the generation rises when the list or readability
    /// changed.
    fn rescan(&self) {
        let looked = Instant::now();
        let scanned = scan(&self.home);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let readable = scanned.is_ok();
        let folders: BTreeSet<String> = scanned.unwrap_or_default().into_iter().collect();
        if folders != state.folders || readable != state.readable {
            state.folders = folders;
            state.readable = readable;
            state.generation = state.generation.saturating_add(1);
        }
        state.looked = looked;
        assert!(state.folders.len() <= FOLDERS_MAX);
    }
}

/// Whether a report of the OS watch may mean the folder list changed. Input: the report.
/// Output: false only for an access (an open or a close), which changes no folder and which
/// Linux also reports for the rescan's own read of the home; true for every other event and
/// for an error.
fn may_change(report: &notify::Result<notify::Event>) -> bool {
    !matches!(report, Ok(event) if event.kind.is_access())
}

/// A live watch of the projects home's top-level folders. The OS folder watch (FSEvents on
/// macOS, inotify on Linux, ReadDirectoryChangesW on Windows) wakes it; every report that
/// may change the list ([`may_change`]) rescans the top level, and a reader of an older list looks again itself, so the list is right even
/// when the OS drops, merges or never sends an event.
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
                looked: Instant::now(),
            }),
        });
        let events = shared.clone();
        let failed = || StorageError("fs_watch_failed".to_owned());
        let mut watcher =
            notify::recommended_watcher(move |report: notify::Result<notify::Event>| {
                if may_change(&report) {
                    events.rescan();
                }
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

    /// True while the home folder can be read; false once it is gone, seen at most two seconds
    /// late.
    pub fn watching(&self) -> bool {
        self.current().readable
    }

    /// Rescans the home now, so a read right after a folder was made, added or removed
    /// shows it before the OS event arrives. Output: none.
    pub fn refresh(&self) {
        self.shared.rescan();
    }

    /// The current top-level folder names, sorted, with the change count, at most two
    /// seconds old. Output: the generation, raised on every change, and at most `FOLDERS_MAX`
    /// names.
    pub fn folders(&self) -> (u64, Vec<String>) {
        let state = self.current();
        (state.generation, state.folders.iter().cloned().collect())
    }

    /// The snapshot, read from the disk again first when it is older than [`LOOK_AGAIN`].
    fn current(&self) -> MutexGuard<'_, Snapshot> {
        if self.lock().looked.elapsed() > LOOK_AGAIN {
            self.shared.rescan();
        }
        self.lock()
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
