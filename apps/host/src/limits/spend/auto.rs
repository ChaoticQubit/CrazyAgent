//! Uses a free reset on its own when every account of a pool is at its limit, by the owner's
//! choice alone: at most once an hour for a pool and once a limit window for an account.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::{Press, key, press, setting};

/// The most pools looked at.
const POOLS_MAX: usize = 64;

/// How long after an attempt a pool gets no other.
const HOUR_MS: i64 = 60 * 60 * 1000;

/// How far apart two reads may place the end of the same limit window.
const SAME_WINDOW_MS: i64 = 10 * 60 * 1000;

/// When the limit that stops an account now ends, by the provider's last read: the latest end
/// of its full windows, none for an account with room, no known end or a reset sent since it
/// was last read.
fn blocked_until(db: &Connection, account: i64, now_ms: i64) -> rusqlite::Result<Option<i64>> {
    let stale: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM model_reset_spends s WHERE s.account=?1
            AND s.sent_ms >= COALESCE((SELECT read_ms FROM model_reset_counts
                WHERE account=?1), 0))",
        [account],
        |row| row.get(0),
    )?;
    if stale {
        return Ok(None);
    }
    let ends: Option<Option<i64>> = db
        .query_row(
            "SELECT MAX(COALESCE(CASE WHEN five_used>=100 AND five_resets>?2
                        THEN five_resets END, 0),
                    COALESCE(CASE WHEN week_used>=100 AND week_resets>?2
                        THEN week_resets END, 0))
             FROM model_limit_polls WHERE account=?1",
            params![account, now_ms],
            |row| row.get(0),
        )
        .optional()?;
    Ok(ends.flatten().filter(|end| *end > 0))
}

/// Each member of a pool in its order with when its limit ends, none when any member has
/// room or the pool has no member.
fn full_pool(
    db: &Connection,
    pool: &str,
    now_ms: i64,
) -> rusqlite::Result<Option<Vec<(i64, i64)>>> {
    let mut statement =
        db.prepare("SELECT account FROM model_pool_members WHERE pool=?1 ORDER BY position")?;
    let members = statement
        .query_map([pool], |row| row.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut full = Vec::with_capacity(members.len());
    for account in members {
        match blocked_until(db, account, now_ms)? {
            Some(end) => full.push((account, end)),
            None => return Ok(None),
        }
    }
    Ok((!full.is_empty()).then_some(full))
}

/// Whether the owner chose to have resets used on their own.
pub(super) fn chosen(db: &Connection) -> rusqlite::Result<bool> {
    Ok(setting(db, "all_limited", "notice")? == "auto_spend"
        && setting(db, "spend_confirm", "confirm_each")? != "off")
}

/// Whether a pool an attempt was made for is still at its limit throughout.
pub(super) fn still_full(db: &Connection, pool: &str, now_ms: i64) -> rusqlite::Result<bool> {
    Ok(full_pool(db, pool, now_ms)?.is_some())
}

/// Queues the one attempt a full pool may make now, for its first member that holds a reset
/// by a count read since that member's last use.
fn queue(db: &Connection, pool: &str, now_ms: i64) -> rusqlite::Result<()> {
    let Some(members) = full_pool(db, pool, now_ms)? else {
        return Ok(());
    };
    let recent: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM model_reset_spends WHERE pool=?1 AND requested_ms>?2)
         OR EXISTS(SELECT 1 FROM model_reset_spends s JOIN model_pool_members m
            ON m.account=s.account WHERE m.pool=?1 AND s.state<>'settled')",
        params![pool, now_ms - HOUR_MS],
        |row| row.get(0),
    )?;
    if recent {
        return Ok(());
    }
    for (account, window_ms) in members {
        let used: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM model_reset_spends
             WHERE account=?1 AND pool IS NOT NULL AND ABS(window_ms-?2)<=?3)",
            params![account, window_ms, SAME_WINDOW_MS],
            |row| row.get(0),
        )?;
        if used || !matches!(press(db, account)?, Ok(Press::New)) {
            continue;
        }
        let Some(key) = key() else {
            return Ok(());
        };
        db.execute(
            "INSERT INTO model_reset_spends(account, key, origin, state, requested_ms, pool,
                window_ms)
             VALUES (?1,?2,'auto','queued',?3,?4,?5)",
            params![account, key, now_ms, pool, window_ms],
        )?;
        return Ok(());
    }
    Ok(())
}

/// Looks at every pool and queues what the owner's auto-spend choice allows now. Inputs: a
/// writing connection and the time.
pub(crate) fn auto(db: &mut Connection, now_ms: u64) -> rusqlite::Result<()> {
    let now_ms = i64::try_from(now_ms).unwrap_or(i64::MAX);
    if !chosen(db)? {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !chosen(&tx)? {
        return Ok(());
    }
    let pools = tx
        .prepare("SELECT id FROM model_pools ORDER BY id LIMIT ?1")?
        .query_map([POOLS_MAX as i64], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for pool in pools {
        queue(&tx, &pool, now_ms)?;
    }
    tx.commit()
}
