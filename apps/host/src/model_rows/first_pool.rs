use super::{ModelRows, SETTLED, failed};
use crate::sdk_storage::{HostLog, StorageCaps};
use crazyagent_plugin_model_access::{FIRST_POOL, FIRST_POOL_NAME, PROJECTS_MAX};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use sdk::Refusal;
use sdk::generated::model_store::PoolRow;
use sdk::generated::storage::Provide as _;

/// The namespace the projects plugin keeps its records in.
const PROJECTS: &str = "projects";

/// Every project the owner has. Input: the transaction. Output: their ids in order, or the
/// store's refusal.
pub(crate) fn projects(tx: &Transaction<'_>) -> Result<Vec<String>, Refusal> {
    let log = HostLog::reading(tx);
    let storage = StorageCaps::new(&log, 0);
    let mut ids = Vec::new();
    let mut after = None;
    loop {
        let page = storage.keys(PROJECTS, after)?;
        let heads = page.keys.iter();
        ids.extend(
            heads
                .filter_map(|key| crazyagent_plugin_projects::head_id(key))
                .map(str::to_owned),
        );
        after = page.keys.last().cloned();
        if !page.more || after.is_none() {
            return Ok(ids);
        }
    }
}

/// The only account that is signed in, keeps a key or was signed out, with whether it can
/// start an agent now. Input: the store. Output: it, or none with no such account or two.
fn sole_account(db: &Connection) -> Result<Option<(i64, bool)>, Refusal> {
    let sql = format!(
        "SELECT a.seq, a.signed_in OR a.keyed OR a.method='url' AS usable
         FROM model_accounts a WHERE {SETTLED}
         AND (usable OR a.seq IN (SELECT account FROM model_signed_out)) LIMIT 2"
    );
    let found = db
        .prepare(&sql)
        .and_then(|mut statement| {
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<Vec<(i64, bool)>>>()
        })
        .map_err(failed)?;
    Ok(match found.as_slice() {
        [one] => Some(*one),
        _ => None,
    })
}

/// The owner's account when it is the only one and can take work now. An account whose
/// sign-in or key was never finished is not counted; one that was signed in and no longer is
/// still counts as an account. Input: the store. Output: its seq, or none.
fn only_account(db: &Connection) -> Result<Option<i64>, Refusal> {
    Ok(sole_account(db)?.and_then(|(account, usable)| usable.then_some(account)))
}

/// Records that the owner has had a pool, so [`make`] never makes one again. Input: the
/// store. Output: nothing, or the store's refusal.
pub(super) fn settle(db: &Connection) -> Result<(), Refusal> {
    db.execute("INSERT OR IGNORE INTO model_first_pool VALUES (1)", [])
        .map(drop)
        .map_err(failed)
}

/// Makes the owner's first pool when it is due: one account that can take work, no pool, and
/// none made or deleted before. It holds that account and the owner's projects, as many as a
/// pool takes. Input: the transaction, which the caller commits whole. Output: nothing, or
/// the store's refusal.
pub(crate) fn make(tx: &Transaction<'_>) -> Result<(), Refusal> {
    let settled: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM model_first_pool) OR EXISTS(SELECT 1 FROM model_pools)",
            [],
            |row| row.get(0),
        )
        .map_err(failed)?;
    if settled {
        return Ok(());
    }
    let Some(account) = only_account(tx)? else {
        return Ok(());
    };
    let mut held = projects(tx)?;
    held.truncate(PROJECTS_MAX);
    ModelRows::new(tx, 0).replace_pool(&PoolRow {
        id: FIRST_POOL.to_owned(),
        name: FIRST_POOL_NAME.to_owned(),
        members: vec![super::unsigned(account)],
        projects: held,
        strategy: None,
        fallback_allowed: false,
    })?;
    settle(tx)
}

/// Gives an account that has just become able to take work for the first time its pool: makes
/// the first pool when it is due, and otherwise fills the pool the host made, under whatever
/// name, when that holds no account and this is the owner's only one. The pool's projects stay
/// as they are. Inputs: the transaction, which the caller commits whole, and the account.
/// Output: nothing, or the store's refusal.
pub(crate) fn arrive(tx: &Transaction<'_>, account: i64) -> Result<(), Refusal> {
    make(tx)?;
    if only_account(tx)? != Some(account) {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO model_pool_members(pool,position,account)
         SELECT id, 0, ?2 FROM model_pools WHERE id=?1
         AND NOT EXISTS (SELECT 1 FROM model_pool_members WHERE pool=?1)",
        params![FIRST_POOL, account],
    )
    .map(drop)
    .map_err(failed)
}

/// Makes the first pool at the start of a host when it is due. Input: a writing connection.
/// Output: nothing, or the store's refusal, after which nothing is kept.
pub(crate) fn start(db: &Connection) -> Result<(), Refusal> {
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(failed)?;
    make(&tx)?;
    tx.commit().map_err(failed)
}

/// Puts a project just added in the pool the host made, while that pool holds the owner's
/// only account and has room and the project is in no pool. Inputs: the transaction and the
/// project. Output: nothing, or the store's refusal.
pub(crate) fn join(tx: &Transaction<'_>, project: &str) -> Result<(), Refusal> {
    let Some((account, _)) = sole_account(tx)? else {
        return Ok(());
    };
    tx.execute(
        "INSERT INTO model_pool_projects(pool,project)
         SELECT pool, ?3 FROM model_pool_members WHERE pool=?1 AND account=?2
         AND NOT EXISTS (SELECT 1 FROM model_pool_projects WHERE project=?3)
         AND (SELECT COUNT(*) FROM model_pool_projects WHERE pool=?1) < ?4",
        params![FIRST_POOL, account, project, PROJECTS_MAX as i64],
    )
    .map(drop)
    .map_err(failed)
}

/// Takes a removed project out of every pool. Inputs: the transaction and the project.
/// Output: nothing, or the store's refusal.
pub(crate) fn leave(tx: &Transaction<'_>, project: &str) -> Result<(), Refusal> {
    tx.execute(
        "DELETE FROM model_pool_projects WHERE project=?1",
        [project],
    )
    .map(drop)
    .map_err(failed)
}
