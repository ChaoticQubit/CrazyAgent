use super::shape::Shape;
use rusqlite::{Connection, Transaction};

/// The tables, indexes and first row of a store of version 1, each made only where it is
/// missing. It never changes: a store of version 1 is one that these statements make.
pub(super) const SHAPE_1: &str = include_str!("shape_1.sql");

/// The tables of the builds before version 1 that version 1 has no more or writes otherwise,
/// each made only where it is missing.
const BEFORE_1: &str = include_str!("before_1.sql");

/// The move tables as the builds that first kept one record for each project wrote them.
const BEFORE_1_EXCHANGE: &str = include_str!("before_1_exchange.sql");

/// One change of an existing store.
#[derive(Clone, Copy)]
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
    let known = [
        Shape::made_by(SHAPE_1)?,
        Shape::made_by(BEFORE_1)?,
        Shape::made_by(BEFORE_1_EXCHANGE)?,
    ];
    Ok(found.has("state") && found.has("events") && found.is_written_as(&known))
}

/// Which of two rows without a time of their own stands, when both are about one project.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Later {
    /// The one version 1 keeps: nothing says which was written last.
    Kept,
    /// The old table's: a build wrote it into a store that was already at version 1.
    Old,
}

/// The tables version 1 has no more.
const OLD_TABLES: [&str; 4] = [
    "model_project_strategy",
    "fs_home_project_pending",
    "fs_home_project_landing",
    "fs_home_project_end",
];

/// Takes the project moves on record from their old tables. A move whose project or exchange
/// version 1 already has another record of stays, with the folder on record for it, until that
/// record is gone.
const MOVES: &str = "INSERT INTO fs_home_project_moves
         (exchange, request, project, origin, target, mode)
     SELECT exchange, request, project, origin, target, mode FROM fs_home_project_pending AS old
     WHERE NOT EXISTS (SELECT 1 FROM fs_home_project_moves AS kept
         WHERE kept.exchange = old.exchange OR kept.project = old.project);
     DELETE FROM fs_home_project_pending AS old WHERE EXISTS (
         SELECT 1 FROM fs_home_project_moves AS kept WHERE kept.exchange = old.exchange
             AND kept.project = old.project AND kept.request = old.request
             AND kept.origin = old.origin AND kept.target = old.target AND kept.mode = old.mode);
     INSERT INTO fs_home_project_move_marks (exchange, device, inode, made_ns)
         SELECT exchange, device, inode, made_ns FROM fs_home_project_landing
         WHERE exchange IN (SELECT exchange FROM fs_home_project_moves)
             AND exchange NOT IN (SELECT exchange FROM fs_home_project_pending)
         ON CONFLICT DO NOTHING;
     DELETE FROM fs_home_project_landing
         WHERE exchange NOT IN (SELECT exchange FROM fs_home_project_pending);";

/// Takes how each project's last move ended; of two, the one that ended later stands.
const ENDS: &str = "INSERT INTO fs_home_project_ends (project, code, at_ms)
         SELECT project, code, at_ms FROM fs_home_project_end WHERE true
         ON CONFLICT (project) DO UPDATE SET code = excluded.code, at_ms = excluded.at_ms
             WHERE excluded.at_ms > fs_home_project_ends.at_ms;
     DROP TABLE fs_home_project_end;";

/// Whether an old table holds a row version 1 can take now. Input: the store. Output: the
/// answer.
///
/// # Errors
///
/// SQLite's when the store cannot be read.
pub(super) fn is_owed(db: &Connection) -> rusqlite::Result<bool> {
    let mut named = db.prepare_cached("SELECT name FROM sqlite_schema WHERE name = ?1")?;
    for table in OLD_TABLES {
        if !named.exists([table])? {
            continue;
        }
        let rows = match table {
            "fs_home_project_landing" => continue,
            "fs_home_project_pending" => {
                "SELECT EXISTS(SELECT 1 FROM fs_home_project_pending AS old
                     WHERE NOT EXISTS (SELECT 1 FROM fs_home_project_moves AS kept
                         WHERE (kept.exchange = old.exchange OR kept.project = old.project)
                             AND NOT (kept.exchange = old.exchange AND kept.project = old.project
                                 AND kept.request = old.request AND kept.origin = old.origin
                                 AND kept.target = old.target AND kept.mode = old.mode)))"
                    .to_owned()
            }
            _ => format!("SELECT EXISTS(SELECT 1 FROM {table})"),
        };
        if db.query_row(&rows, [], |row| row.get(0))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Puts the rows of each table that version 1 has no more where version 1 keeps them, and
/// drops each old table that is then empty. Inputs: the open transaction of a store that has
/// every table of version 1, and which of two rows stands.
///
/// # Errors
///
/// SQLite's when a statement fails.
pub(super) fn carry(tx: &Transaction<'_>, later: Later) -> rusqlite::Result<()> {
    tx.execute_batch(BEFORE_1)?;
    let strategy = match later {
        Later::Kept => "DO NOTHING",
        Later::Old => "(key) DO UPDATE SET value = excluded.value",
    };
    tx.execute_batch(&format!(
        "INSERT INTO model_settings (key, value)
             SELECT 'project_strategy:' || project, strategy FROM model_project_strategy WHERE true
             ON CONFLICT {strategy};
         DROP TABLE model_project_strategy;"
    ))?;
    tx.execute_batch(MOVES)?;
    tx.execute_batch(ENDS)?;
    let emptied: bool = tx.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM fs_home_project_pending)
             AND NOT EXISTS(SELECT 1 FROM fs_home_project_landing)",
        [],
        |row| row.get(0),
    )?;
    match emptied {
        true => tx.execute_batch(
            "DROP TABLE fs_home_project_pending; DROP TABLE fs_home_project_landing;",
        ),
        false => Ok(()),
    }
}

/// Gives the spent resets of a store made before they named their pool the two columns that
/// do. They stay empty: no such attempt says which pool or window it was for.
const SPENDS: &str = "ALTER TABLE model_reset_spends ADD COLUMN pool TEXT;
     ALTER TABLE model_reset_spends ADD COLUMN window_ms INTEGER;";

/// Brings a store of any build before version 1 to it: makes what the store never had, then
/// carries the rows of each table that version 1 writes otherwise. Such a store may have been
/// open in several of those builds, so it can hold an old table, the new one, or both.
fn adopt(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(SHAPE_1)?;
    carry(tx, Later::Kept)?;
    let pooled: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('model_reset_spends') WHERE name = 'pool')",
        [],
        |row| row.get(0),
    )?;
    match pooled {
        true => Ok(()),
        false => tx.execute_batch(SPENDS),
    }
}
