//! Uses a free reset on its own when every account of a pool is at its limit, by the owner's
//! choice alone: at most once an hour for a pool and once a limit window for an account. A
//! reset the owner used by hand counts as one of these.

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::super::FRESH;
use super::{Press, key, press, setting};

/// The most pools looked at.
const POOLS_MAX: usize = 64;

/// How long after an attempt a pool gets no other.
const HOUR_MS: i64 = 60 * 60 * 1000;

/// How far apart two reads may place the end of the same limit window.
const SAME_WINDOW_MS: i64 = 10 * 60 * 1000;

/// The answers that say a sent request used no reset.
const NONE_USED: &str = "('nothing_to_reset','no_credit','usage_spend_refused',
    'usage_sign_in_lapsed','usage_rate_limited','curl_missing')";

/// What a look at the pools goes by: the wall clock and the accounts this host run read
/// lately by a clock that is never set back.
#[derive(Clone, Copy)]
pub(super) struct Now<'a> {
    pub ms: i64,
    pub fresh: &'a BTreeSet<i64>,
}

/// Whether an account's stored limits say how it stands now: its last read worked and is
/// recent by both clocks. One stamped ahead of the wall clock is not.
fn read_lately(db: &Connection, account: i64, now: Now<'_>) -> rusqlite::Result<bool> {
    if !now.fresh.contains(&account) {
        return Ok(false);
    }
    let oldest = now.ms.saturating_sub(FRESH.as_millis() as i64);
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM model_limit_polls p JOIN model_limit_reads r
            ON r.account=p.account WHERE p.account=?1 AND p.code IS NULL
            AND r.read_ms BETWEEN ?2 AND ?3)",
        params![account, oldest, now.ms],
        |row| row.get(0),
    )
}

/// When the limit that stops an account now ends, by the provider's last read: the latest end
/// of its full windows, none for an account with room, no known end, no recent read or a
/// reset sent since it was last read.
fn blocked_until(db: &Connection, account: i64, now: Now<'_>) -> rusqlite::Result<Option<i64>> {
    if !read_lately(db, account, now)? {
        return Ok(None);
    }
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
    window_end(db, account, now.ms)
}

/// When the limit that stops an account ends by its last read, however old: the latest end of
/// its full windows still ahead, none when no window is full. Inputs: the store, the account
/// and the time.
pub(super) fn window_end(
    db: &Connection,
    account: i64,
    now_ms: i64,
) -> rusqlite::Result<Option<i64>> {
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

fn members(db: &Connection, pool: &str) -> rusqlite::Result<Vec<i64>> {
    db.prepare("SELECT account FROM model_pool_members WHERE pool=?1 ORDER BY position")?
        .query_map([pool], |row| row.get(0))?
        .collect()
}

/// Each member of a pool in its order with when its limit ends, none when any member has
/// room or the pool has no member.
fn full_pool(
    db: &Connection,
    pool: &str,
    now: Now<'_>,
) -> rusqlite::Result<Option<Vec<(i64, i64)>>> {
    let members = members(db, pool)?;
    let mut full = Vec::with_capacity(members.len());
    for account in members {
        match blocked_until(db, account, now)? {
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

/// Whether a pool had its turn within the hour: an attempt made for it, or one of any origin
/// for a member that is open or may have used a reset. Inputs: the store, the pool, the
/// attempt that asks, none for a new one, and the time.
fn had_its_turn(
    db: &Connection,
    pool: &str,
    asking: Option<i64>,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM model_reset_spends s WHERE s.id IS NOT ?2
                AND ((s.pool=?1 AND s.requested_ms>?3)
                  OR (s.account IN (SELECT account FROM model_pool_members WHERE pool=?1)
                    AND (s.state<>'settled'
                      OR (s.sent_ms>?3 AND s.outcome NOT IN {NONE_USED})))))"
        ),
        params![pool, asking, now_ms.saturating_sub(HOUR_MS)],
        |row| row.get(0),
    )
}

/// Why an attempt made for a pool may not leave now: a member was not read lately, the pool
/// had another turn since, or it is no longer at its limit throughout or without the account.
/// None when it may. Inputs: the store, the attempt, its pool and account, and the time.
pub(super) fn held_back(
    db: &Connection,
    attempt: i64,
    pool: &str,
    account: i64,
    now: Now<'_>,
) -> rusqlite::Result<Option<&'static str>> {
    if had_its_turn(db, pool, Some(attempt), now.ms)? {
        return Ok(Some("usage_reset_just_used"));
    }
    for member in members(db, pool)? {
        if !read_lately(db, member, now)? {
            return Ok(Some("usage_reading_old"));
        }
    }
    let full = full_pool(db, pool, now)?.unwrap_or_default();
    let still = full.iter().any(|(member, _)| *member == account);
    Ok((!still).then_some("usage_pool_open"))
}

/// Queues the one attempt a full pool may make now, for its first member that holds a reset
/// by a count read since that member's last use.
fn queue(db: &Connection, pool: &str, now: Now<'_>) -> rusqlite::Result<()> {
    let Some(members) = full_pool(db, pool, now)? else {
        return Ok(());
    };
    let now_ms = now.ms;
    if had_its_turn(db, pool, None, now_ms)? {
        return Ok(());
    }
    for (account, window_ms) in members {
        let used: bool = db.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM model_reset_spends
                 WHERE account=?1 AND ABS(window_ms-?2)<=?3 AND (state<>'settled'
                    OR (sent_ms IS NOT NULL
                        AND (pool IS NOT NULL OR outcome NOT IN {NONE_USED}))))"
            ),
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
/// writing connection, the time and the accounts read lately.
pub(crate) fn auto(
    db: &mut Connection,
    now_ms: u64,
    fresh: &BTreeSet<i64>,
) -> rusqlite::Result<()> {
    let ms = i64::try_from(now_ms).unwrap_or(i64::MAX);
    let now = Now { ms, fresh };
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
        queue(&tx, &pool, now)?;
    }
    tx.commit()
}
