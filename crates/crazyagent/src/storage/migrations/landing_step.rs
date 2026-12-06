use kernel_storage::StorageError;
use rusqlite::Transaction;

/// Step 17: the landing tables go on the state log. The step owes the first
/// snapshot run of every landing table the store has to the open's log writers, which
/// append it once a pending settings publication is settled; a store with no landing row
/// gets none. Input: the open upgrade transaction. Output: Ok or the store's refusal.
pub(super) fn landing_on_the_log(tx: &Transaction<'_>) -> Result<(), StorageError> {
    assert!(
        !tx.is_autocommit(),
        "a step runs inside the upgrade transaction"
    );
    crate::storage::opening::owe(tx, "landing")?;
    assert!(
        !tx.is_autocommit(),
        "a step leaves the upgrade transaction open"
    );
    Ok(())
}
