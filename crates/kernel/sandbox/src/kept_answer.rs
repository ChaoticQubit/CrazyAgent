use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// One file as it stood when an answer about it was read: its path, node, size and the times of
/// its last change, so a replaced or rewritten file is another one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileMark {
    path: PathBuf,
    node: (u64, u64),
    size: u64,
    changed: [(i64, i64); 2],
}

impl FileMark {
    /// Reads a file's mark, following links. Input: the path. Output: the mark, or none when the
    /// file cannot be read.
    pub(crate) fn read(path: &Path) -> Option<Self> {
        let found = std::fs::metadata(path).ok()?;
        Some(Self {
            path: path.to_path_buf(),
            node: (found.dev(), found.ino()),
            size: found.size(),
            changed: [
                (found.mtime(), found.mtime_nsec()),
                (found.ctime(), found.ctime_nsec()),
            ],
        })
    }
}

/// A good answer of a costly probe with what it was asked for.
pub(crate) struct KeptAnswer<K, V>(Mutex<Option<(K, V)>>);

impl<K: PartialEq, V: Copy> KeptAnswer<K, V> {
    pub(crate) const fn none() -> Self {
        Self(Mutex::new(None))
    }

    /// The kept answer when it was read for the same `asked`, else the probe's, which is kept in
    /// its place only when there is one; what was kept for something else is dropped first. No
    /// lock is held while the probe runs, and a probe with no answer gives the one another caller
    /// found meanwhile. Inputs: what the answer depends on and the probe. Output: the answer, or
    /// none.
    pub(crate) fn answer(&self, asked: K, probe: impl FnOnce() -> Option<V>) -> Option<V> {
        if let Some(known) = self.known(&asked) {
            return Some(known);
        }
        let Some(found) = probe() else {
            return self.known(&asked);
        };
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some((asked, found));
        Some(found)
    }

    /// What is kept for `asked`; an answer kept for something else is dropped.
    fn known(&self, asked: &K) -> Option<V> {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.as_ref().is_some_and(|(known, _)| known != asked) {
            *kept = None;
        }
        kept.as_ref().map(|(_, answer)| *answer)
    }
}

#[cfg(test)]
mod tests;
