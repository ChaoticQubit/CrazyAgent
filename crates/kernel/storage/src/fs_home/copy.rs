use super::platform::is_swapped;
use super::refused;
use crate::StorageError;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// How many entries and folder levels a copy or its check goes through before it stops
/// with `home_copy_too_large`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyBounds {
    pub entries: u64,
    pub depth: usize,
}

pub const COPY_BOUNDS: CopyBounds = CopyBounds {
    entries: 4_000_000,
    depth: 256,
};

pub(super) const ENTRIES_MAX: u64 = COPY_BOUNDS.entries;
pub(super) const DEPTH_MAX: usize = COPY_BOUNDS.depth;
pub(super) const CHUNK_BYTES: usize = 64 * 1024;
/// How long before a move's check a source entry may have been modified for its stamp to
/// count as unproven: longer than a coarse clock tick (up to 10 ms on Linux) and than the
/// 2 second modify times of FAT volumes, within which a later same-size write keeps the
/// stamp.
pub(super) const STAMP_SETTLE: Duration = Duration::from_secs(4);

/// What a copy reports while it works and the stop it obeys: the entries copied and checked
/// so far, and a stop asked between entries, which ends the copy before clearing starts.
#[derive(Debug, Default)]
pub(crate) struct CopyProgress {
    pub(super) copied: AtomicU64,
    pub(super) checked: AtomicU64,
    stop: AtomicBool,
}

impl CopyProgress {
    /// Ok while no stop was asked, else `home_add_cancelled`, logged without a path.
    pub(super) fn go_on(&self) -> Result<(), StorageError> {
        if !self.stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        eprintln!("home_add_cancelled");
        Err(refused("home_add_cancelled"))
    }
}

/// The refusal for a moved source a clear left part of, logged by count, never by path.
/// Input: how many entries stayed. Output: `home_move_source_left`.
pub(super) fn source_left(kept: u64) -> StorageError {
    assert!(kept > 0);
    eprintln!("home_move_source_left kept={kept}");
    refused("home_move_source_left")
}

/// The refusal for one failed step of an add, logged by step and errno, never by path: a
/// file still only in iCloud (EDEADLK, what macOS answers a launchd agent that may not
/// download it), a folder macOS privacy or its permissions keep CrazyAgent from (EPERM,
/// EACCES), or else the step's own code. Inputs: the step, the error and that code.
/// Output: the refusal.
pub(super) fn failed_step(step: &str, error: &std::io::Error, other: &'static str) -> StorageError {
    assert!(!step.is_empty() && other.starts_with("home_"));
    let code = match error.kind() {
        std::io::ErrorKind::Deadlock => "home_icloud_not_downloaded",
        std::io::ErrorKind::PermissionDenied => "home_permission_denied",
        _ => other,
    };
    let errno = error.raw_os_error().unwrap_or(0);
    eprintln!("home_add_step_failed step={step} code={code} errno={errno}");
    refused(code)
}

/// The refusal for one failed step of a copy or a refill, logged as [`failed_step`] logs:
/// `home_copy_entry_swapped` for an entry replaced or swapped for a link while the walk ran,
/// and for anything a refill met where nothing was; `home_copy_names_fold` for a copy that
/// met a name its target holds already, a second source name the target folds into one by
/// case or normalization; on Windows, the code a platform refusal carries; else
/// [`failed_step`]'s code. Inputs: the step, the error and whether a name held already is
/// a fold. Output: the refusal.
pub(super) fn copy_failed(step: &str, error: &std::io::Error, fold: bool) -> StorageError {
    assert!(!step.is_empty());
    let errno = error.raw_os_error().unwrap_or(0);
    #[cfg(windows)]
    if let Some(code) = super::platform::refusal_code(error) {
        eprintln!("home_add_step_failed step={step} code={code} errno={errno}");
        return refused(code);
    }
    let held = error.kind() == std::io::ErrorKind::AlreadyExists;
    if is_swapped(error) || (held && !fold) {
        eprintln!("home_add_step_failed step={step} code=home_copy_entry_swapped errno={errno}");
        return refused("home_copy_entry_swapped");
    }
    if held {
        eprintln!("home_add_step_failed step={step} code=home_copy_names_fold errno={errno}");
        return refused("home_copy_names_fold");
    }
    failed_step(step, error, "home_copy_failed")
}

/// The refusal for a placeholder an add step met: its data lives only in iCloud, and
/// reading it would fail or fetch it, so nothing of it is copied, checked or deleted.
/// Input: the step. Output: `home_icloud_not_downloaded`, logged by step, never by path.
pub(super) fn still_in_icloud(step: &str) -> StorageError {
    assert!(!step.is_empty());
    eprintln!("home_add_step_failed step={step} code=home_icloud_not_downloaded cause=dataless");
    refused("home_icloud_not_downloaded")
}

/// The most entries of one folder the staging sweep reads.
pub(super) const STAGING_SCAN_MAX: usize = 65_536;

/// The name every copy staging folder starts with; an add's is this and a random token.
pub(crate) const ADD_STAGING: &str = ".crazyagent-adding-";
