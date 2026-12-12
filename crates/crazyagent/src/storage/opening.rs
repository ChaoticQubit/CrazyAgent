use super::{EngineError, error, settings};
use rusqlite::{Connection, Transaction, TransactionBehavior};

/// The proof that a write runs while storage opens its database under the open's exclusive
/// lock, before any engine host of that database starts. The storage open and its schema
/// steps are the only writers that hold one, and only storage makes one (v2.5 L6). It
/// carries the open's clock for the events those writers append.
#[derive(Clone, Debug)]
pub struct Opening {
    at_ms: u64,
}

impl Opening {
    /// The proof for one storage open. Input: the open's clock, in ms since the epoch.
    /// Output: the proof.
    #[cfg(test)]
    pub(in crate::storage) fn new(at_ms: u64) -> Self {
        assert!(at_ms > 0, "an opening reads the clock");
        let opening = Self { at_ms };
        assert_eq!(opening.at_ms(), at_ms);
        opening
    }

    /// The proof for one storage open at the system clock's now, on every platform the open
    /// runs on. Output: the proof.
    pub(in crate::storage) fn now() -> Self {
        let at_ms = kernel_storage::state_log::Clock::System.now_ms();
        assert!(at_ms > 0, "an opening reads the clock");
        Self { at_ms }
    }

    /// The open's clock, which the events of its writers carry. Output: ms since the epoch.
    pub fn at_ms(&self) -> u64 {
        self.at_ms
    }

    /// A proof for rows outside storage. Input: the clock. Output: the proof.
    #[cfg(test)]
    pub(crate) fn for_test(at_ms: u64) -> Self {
        Self::new(at_ms)
    }
}

/// One aggregate's first log run: rows written before the log reach replay through one
/// snapshot run. Inputs: the open's transaction and proof. Output: whether a run was
/// appended, or the log's refusal.
type FirstRun = fn(&Transaction<'_>, Opening) -> Result<bool, EngineError>;

/// The first log runs the schema steps owe, in step order, by the aggregate name a step
/// queues: each runs at the next open, after a pending settings publication is settled.
const FIRST_RUNS: [(&str, FirstRun); 6] = [
    ("worktrees", crate::worktrees::log::first_run),
    ("settings", crate::settings_log::first_run),
    ("memory", crate::memory::log::first_run),
    ("sessions", crate::sessions_log::first_run),
    ("landing", crate::landing_log::first_run),
    ("session_turns", crate::sessions_log::first_run_turns),
];

/// The queue of first log runs that schema steps owe the next open.
const OWED: &str =
    "CREATE TABLE IF NOT EXISTS log_first_runs_owed (aggregate TEXT PRIMARY KEY NOT NULL)";

/// Queues an aggregate's first log run for the open's log writers, so an upgrade appends
/// nothing to the log before a pending settings publication is settled. Inputs: the upgrade
/// transaction and the aggregate's name in [`FIRST_RUNS`]. Output: Ok or the store's refusal.
pub(in crate::storage) fn owe(tx: &Transaction<'_>, aggregate: &str) -> Result<(), EngineError> {
    assert!(
        FIRST_RUNS.iter().any(|(name, _)| *name == aggregate),
        "a step owes a known first run"
    );
    tx.execute_batch(OWED).map_err(error)?;
    tx.execute(
        "INSERT OR IGNORE INTO log_first_runs_owed(aggregate) VALUES (?1)",
        [aggregate],
    )
    .map_err(error)?;
    Ok(())
}

/// The open's writers that append to the state log, run after `settings::recover` settled
/// any pending publication so none moves the revision it waits on: the first runs the
/// schema steps owe, then the worktrees and memory sweeps. Input: the writable connection.
/// Output: Ok or the first refusal.
pub(in crate::storage) fn open_log_writers(connection: &Connection) -> Result<(), EngineError> {
    run_owed_first_runs(connection)?;
    let opened = Opening::now();
    crate::worktrees::log::sweep(connection, opened.clone())?;
    crate::memory::log::sweep(connection, opened)?;
    Ok(())
}

/// Runs the first log runs the schema steps owe, in step order, one transaction each, so a
/// stop between them leaves only the rest owed. Input: the writable connection, with no
/// settings publication pending. Output: Ok or the first refusal.
pub(in crate::storage) fn run_owed_first_runs(connection: &Connection) -> Result<(), EngineError> {
    assert!(
        !settings::pending(connection)?,
        "no settings publication is pending when an open-time log writer starts"
    );
    assert!(
        connection.is_autocommit(),
        "the writers own their transactions"
    );
    connection.execute_batch(OWED).map_err(error)?;
    for (aggregate, first_run) in FIRST_RUNS {
        let tx = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)
            .map_err(error)?;
        let owed = tx
            .execute(
                "DELETE FROM log_first_runs_owed WHERE aggregate=?1",
                [aggregate],
            )
            .map_err(error)?;
        if owed == 1 {
            first_run(&tx, Opening::now())?;
        }
        tx.commit().map_err(error)?;
    }
    let left: i64 = connection
        .query_row("SELECT count(*) FROM log_first_runs_owed", [], |row| {
            row.get(0)
        })
        .map_err(error)?;
    assert_eq!(left, 0, "every owed first run ran");
    Ok(())
}
