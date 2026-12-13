use kernel_storage::StorageError;
use rusqlite::Transaction;

/// Step 13: the worktrees aggregate goes on the state log. The step owes the
/// first snapshot run of worktree rows written before the log to the open's log writers,
/// which append it once a pending settings publication is settled; a store with no worktree
/// row gets none. Input: the open upgrade transaction. Output: Ok or the store's refusal.
pub(super) fn worktrees_on_the_log(tx: &Transaction<'_>) -> Result<(), StorageError> {
    crate::storage::opening::owe(tx, "worktrees")?;
    assert!(
        !tx.is_autocommit(),
        "a step leaves the upgrade transaction open"
    );
    Ok(())
}
