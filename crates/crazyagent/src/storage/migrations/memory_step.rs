use kernel_storage::StorageError;
use rusqlite::Transaction;

/// Step 15: the memory aggregate goes on the state log. The step owes the first
/// snapshot run of the 14 memory tables to the open's log writers, which append it once a
/// pending settings publication is settled; a store with no memory row, or whose memory is
/// already on the log, gets none. Input: the open upgrade transaction. Output: Ok or the
/// store's refusal.
pub(super) fn memory_on_the_log(tx: &Transaction<'_>) -> Result<(), StorageError> {
    crate::storage::opening::owe(tx, "memory")?;
    assert!(
        !tx.is_autocommit(),
        "a step leaves the upgrade transaction open"
    );
    Ok(())
}
