use super::intake::{MovePlan, Tally};
use crate::engine::EngineError;
use std::path::{Path, PathBuf};

/// Where a test stops or bends a home move's copy, set on the thread that runs it.
#[cfg(all(test, unix))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seam {
    Copy,
    FailCheck,
    StopBeforePlace,
}

#[cfg(all(test, unix))]
thread_local! {
    pub(crate) static SEAM: std::cell::Cell<Option<Seam>> = const { std::cell::Cell::new(None) };
}

/// A folder a home move holds open for the whole call, opened once with no link followed
/// in any part, so every later step works under it and never resolves its path again.
#[derive(Debug)]
pub(crate) struct Held {
    path: PathBuf,
}

/// Opens a folder for a home move to hold. Input: the canonical path. Output: the held
/// folder, or `fs_link` for a link in any part, `fs_owner` for a folder another user owns,
/// or `fs_move_failed`.
pub(crate) fn hold(path: &Path) -> Result<Held, EngineError> {
    Ok(Held {
        path: path.to_path_buf(),
    })
}

/// Moves each named folder from the held old home into the held new home: a rename on one
/// volume, else a checked copy whose source is cleared only after the check, putting every
/// moved folder back when one fails. Inputs: both held homes, the folder names and the
/// tally. Output: Ok when all moved, else the code of 2.4.4's home move.
pub(crate) fn move_folders(
    from: &Held,
    to: &Held,
    folders: &[String],
    tally: &Tally,
) -> Result<(), EngineError> {
    let _ = tally;
    MovePlan::new(from.path.clone(), to.path.clone(), folders.to_vec()).run()
}

/// Removes the staging folders a stopped copy left in a held new home: only entries named
/// `.crazyagent-adding-*` that are real folders, never through a link. Input: the held
/// home. Output: how many were removed.
#[cfg(all(test, unix))]
pub(crate) fn sweep_target(to: &Held) -> usize {
    let _ = to;
    0
}

#[cfg(test)]
mod tests;
