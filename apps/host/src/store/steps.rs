use super::shape::Shape;
use rusqlite::Transaction;

/// The tables, indexes and first row of a store of version 1, each made only where it is
/// missing. It never changes: a store of version 1 is one that these statements make.
pub(super) const SHAPE_1: &str = include_str!("shape_1.sql");

/// One change of an existing store.
pub(super) struct Step {
    /// The version the store is at once the step ran.
    pub(super) to: i64,
    /// The change, made in the caller's transaction, which it leaves open.
    pub(super) run: fn(&Transaction<'_>) -> rusqlite::Result<()>,
}

/// Every change of an existing store, in the order they run. A change of any table's or
/// index's text adds one here, numbered one higher than the last, whose statements are never
/// changed afterwards.
pub(super) const STEPS: &[Step] = &[Step { to: 1, run: adopt }];

/// The version a store has after the last of `steps`. Input: the steps. Output: it.
///
/// # Panics
///
/// When the steps are not numbered 1, 2, 3 and so on.
pub(super) fn newest(steps: &[Step]) -> i64 {
    let mut newest = 0;
    for step in steps {
        newest += 1;
        assert_eq!(step.to, newest, "the steps of a store count up from 1");
    }
    assert!(newest >= 1, "a store has at least one version");
    newest
}

/// Whether a store with no version is one an earlier 2.5 build made: it holds the `state` and
/// `events` tables every such build made first, and each table it shares with those builds is
/// written as one of them wrote it. Inputs: the store and its shape. Output: the answer.
///
/// # Errors
///
/// SQLite's when the known shapes cannot be made.
pub(super) fn is_unnumbered(found: &Shape) -> rusqlite::Result<bool> {
    let known = [Shape::made_by(SHAPE_1)?];
    Ok(found.has("state") && found.has("events") && found.is_written_as(&known))
}

/// Brings a store of any build before version 1 to it: makes what the store never had.
fn adopt(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(SHAPE_1)
}
