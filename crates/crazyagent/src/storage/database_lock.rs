use super::*;

/// Releases the engine database lock and reports whether the unlock succeeded.
/// Takes the hold. Returns once the lock is released, or `database_lock_release_failed`.
pub(super) fn release_database_lock(lock: EngineLock) -> Result<(), EngineError> {
    unlock_database(&lock.file)
}

/// Unlocks the engine database lock file on Windows over the range `private::lock` took.
/// Takes the locked file. Returns `database_lock_release_failed` when the unlock fails.
#[cfg(windows)]
pub(super) fn unlock_database(file: &std::fs::File) -> Result<(), EngineError> {
    private::unlock(file).map_err(|e| error(format!("database_lock_release_failed: {e}")))
}

#[cfg(unix)]
pub(super) fn unlock_database(file: &std::fs::File) -> Result<(), EngineError> {
    rustix::fs::flock(file, rustix::fs::FlockOperation::Unlock)
        .map_err(|e| error(format!("database_lock_release_failed: {e}")))
}
