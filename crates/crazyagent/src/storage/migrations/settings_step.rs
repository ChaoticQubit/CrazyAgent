use kernel_storage::StorageError;
use rusqlite::Transaction;

/// Step 14: the settings aggregate goes on the state log. The step makes any
/// settings table missing, then owes the first snapshot run of every settings table to the
/// open's log writers, which append it once a pending settings publication is settled; a
/// store with no settings row gets none. Input: the open upgrade transaction. Output: Ok or
/// the store's refusal.
pub(super) fn settings_on_the_log(tx: &Transaction<'_>) -> Result<(), StorageError> {
    if super::has_table(tx, "state")? {
        crate::settings_log::initialize(tx)?;
    }
    crate::storage::opening::owe(tx, "settings")?;
    assert!(
        !tx.is_autocommit(),
        "a step leaves the upgrade transaction open"
    );
    Ok(())
}

/// Step 16: master sessions, conversation entries and agent texts go on the state
/// log. The step owes the first snapshot run of all seven sessions tables to the open's log
/// writers, which append it once a pending settings publication is settled, texts and
/// bodies kept as digests; a store with no row in them gets none. Input: the open upgrade
/// transaction. Output: Ok or the store's refusal.
pub(super) fn sessions_on_the_log(tx: &Transaction<'_>) -> Result<(), StorageError> {
    crate::storage::opening::owe(tx, "sessions")?;
    assert!(
        !tx.is_autocommit(),
        "a step leaves the upgrade transaction open"
    );
    Ok(())
}

/// Step 18: master turns, preparations, waiting Resolves and profile receipts
/// go on the state log. It gives the sessions marks table its seven-table check, then owes
/// the open's log writers one snapshot run of all seven sessions tables, which they append
/// once a pending settings publication is settled, unless the log already holds an event or
/// chunk of the four. Input: the open upgrade transaction. Output: Ok or the store's refusal.
pub(super) fn session_turns_on_the_log(tx: &Transaction<'_>) -> Result<(), StorageError> {
    crate::sessions_log::turns::widen_touched(tx)?;
    crate::storage::opening::owe(tx, "session_turns")?;
    assert!(
        !tx.is_autocommit(),
        "a step leaves the upgrade transaction open"
    );
    Ok(())
}
