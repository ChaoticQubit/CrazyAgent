//! What the store holds about each account's free resets, read and forgotten with no sign-in
//! and no network.

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use sdk::generated::model_store::ResetRow;

use super::POLLED;

pub(crate) const NONE_LEFT: &str = "usage_no_reset";
pub(crate) const UNKNOWN_COUNT: &str = "usage_reset_unknown";
pub(crate) const LIKELY_USED: &str = "usage_reset_likely_used";

/// The wall clock in milliseconds since the epoch.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// What a press on an account would do.
pub(crate) enum Press {
    New,
    Again(#[cfg_attr(not(unix), expect(dead_code))] i64),
    Waiting,
}

/// What a press would do by what is held now, the owner's choices aside. Inputs: the store
/// and the account. Output: it, or the fixed code of why nothing.
pub(crate) fn press(
    db: &Connection,
    account: i64,
) -> rusqlite::Result<Result<Press, &'static str>> {
    let provider: Option<String> = db
        .query_row(
            &format!(
                "SELECT a.provider FROM model_accounts a WHERE a.seq=?1 AND {POLLED}
                 AND a.seq NOT IN (SELECT account FROM model_key_steps)"
            ),
            [account],
            |row| row.get(0),
        )
        .optional()?;
    match provider.as_deref() {
        Some("chatgpt") => {}
        Some(_) => return Ok(Err("usage_spend_not_in_app")),
        None => return Ok(Err("account_not_found")),
    }
    let held: Option<(i64, i64)> = db
        .query_row(
            "SELECT count, read_ms FROM model_reset_counts WHERE account=?1",
            [account],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let open: Option<(i64, String, Option<i64>)> = db
        .query_row(
            "SELECT id, state, held FROM model_reset_spends WHERE account=?1 AND state<>'settled'",
            [account],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    if let Some((id, state, before)) = open {
        return Ok(match state.as_str() {
            "unknown" if went_down(held.map(|held| held.0), before) => Err(LIKELY_USED),
            "unknown" => Ok(Press::Again(id)),
            _ => Ok(Press::Waiting),
        });
    }
    let used_ms: Option<i64> = db.query_row(
        "SELECT MAX(settled_ms) FROM model_reset_spends WHERE account=?1 AND sent_ms IS NOT NULL",
        [account],
        |row| row.get(0),
    )?;
    Ok(match held {
        Some((_, read_ms)) if used_ms.is_some_and(|used| read_ms <= used) => Err(UNKNOWN_COUNT),
        Some((0, _)) => Err(NONE_LEFT),
        Some(_) => Ok(Press::New),
        None => Err(UNKNOWN_COUNT),
    })
}

/// Whether fewer resets are held than when the attempt first left, which says it was used.
pub(crate) fn went_down(now: Option<i64>, before: Option<i64>) -> bool {
    now.zip(before).is_some_and(|(now, before)| now < before)
}

/// Every account asked for limits with its resets and latest attempt. Input: the store.
pub(crate) fn rows(db: &Connection) -> rusqlite::Result<Vec<ResetRow>> {
    let mut statement = db.prepare(&format!(
        "SELECT a.seq, c.count, c.expires_ms, c.read_ms, s.state, s.outcome, s.origin,
                s.requested_ms, s.settled_ms
         FROM model_accounts a
         LEFT JOIN model_reset_counts c ON c.account=a.seq
         LEFT JOIN model_reset_spends s ON s.id=
            (SELECT MAX(id) FROM model_reset_spends WHERE account=a.seq)
         WHERE {POLLED} AND a.seq NOT IN (SELECT account FROM model_key_steps)
         ORDER BY a.seq"
    ))?;
    let time = |at: Option<i64>| at.and_then(|at| u64::try_from(at).ok());
    let rows = statement.query_map([], |row| {
        let account: i64 = row.get(0)?;
        let pressed = press(db, account)?;
        Ok(ResetRow {
            account: u64::try_from(account).unwrap_or_default(),
            count: row.get(1)?,
            expires_ms: time(row.get(2)?),
            read_ms: time(row.get(3)?),
            ready: matches!(pressed, Ok(Press::New | Press::Again(_))),
            blocked: pressed.err().map(str::to_owned),
            state: row.get(4)?,
            outcome: row.get(5)?,
            origin: row.get(6)?,
            requested_ms: time(row.get(7)?),
            settled_ms: time(row.get(8)?),
        })
    })?;
    rows.collect()
}

/// Ends an account's open attempts when its sign-in goes or another comes, so the next login
/// is never charged for them, and forgets its count. Inputs: the store and the account.
pub(crate) fn sign_in_over(db: &Connection, account: i64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE model_reset_spends SET state='settled', settled_ms=?2,
            outcome=CASE WHEN sent_ms IS NULL THEN 'usage_spend_signed_out'
                ELSE 'usage_spend_signed_out_unknown' END
         WHERE account=?1 AND state<>'settled'",
        params![account, now_ms() as i64],
    )?;
    forget_count(db, account)
}

/// Forgets an account's reset count. Inputs: the store and the account.
fn forget_count(db: &Connection, account: i64) -> rusqlite::Result<()> {
    db.execute("DELETE FROM model_reset_counts WHERE account=?1", [account])?;
    Ok(())
}

/// Forgets a removed account's count and attempts. Inputs: the store and the account.
pub(crate) fn forget(db: &Connection, account: i64) -> rusqlite::Result<()> {
    forget_count(db, account)?;
    db.execute("DELETE FROM model_reset_spends WHERE account=?1", [account])?;
    Ok(())
}
