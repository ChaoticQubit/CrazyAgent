use crate::engine::EngineError;
use kernel_storage::StorageError;
use kernel_storage::fs_home::watch as kernel;
use std::path::Path;

pub use kernel::{FOLDERS_MAX, HomeWatch};

/// Maps a kernel projects home failure to the engine code the owner's clients know.
/// Input: the kernel error. Output: `projects_home_watch_failed` for a refused OS watch,
/// `projects_home_unreadable` for a home that cannot be read, or the kernel code as is.
pub(crate) fn engine_error(error: StorageError) -> EngineError {
    let code = match error.0.as_str() {
        "fs_watch_failed" => "projects_home_watch_failed",
        "fs_watch_unreadable" => "projects_home_unreadable",
        other => other,
    };
    EngineError(code.to_owned())
}

/// Lists the top-level folders of a projects home through the kernel scan. Input: the home
/// folder. Output: the sorted names, at most `FOLDERS_MAX`, or `projects_home_unreadable`.
pub fn scan(home: &Path) -> Result<Vec<String>, EngineError> {
    kernel::scan(home).map_err(engine_error)
}

/// Lists every top-level folder of a projects home, for a move that must take them all.
/// Input: the home folder. Output: the sorted names uncut, None past `FOLDERS_MAX`, or
/// `projects_home_unreadable`.
pub(super) fn scan_all(home: &Path) -> Result<Option<Vec<String>>, EngineError> {
    kernel::scan_all(home).map_err(engine_error)
}
