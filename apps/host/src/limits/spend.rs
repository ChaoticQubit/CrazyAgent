//! The ledger of free reset spends: one open attempt per account, its key saved before the
//! request leaves and only a definite answer closing it.

use std::collections::BTreeSet;

use kernel_security::secret::Piece::{Escaped, Plain};
use kernel_security::secret::sized;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sdk::generated::model_store::ResetRow;
use serde_json::Value;

mod auto;

pub(super) use auto::auto;

use super::{Endpoints, LAPSED, RATE_LIMITED, command, now_ms};
use crate::agents::UsageSignIn;
use crate::model_rows::POLLED;
use kernel_sandbox::egress::exchange;

/// The most free resets a reply may name.
const COUNT_MAX: u64 = 1000;

/// How often a first send is tried when its sign-in cannot be read.
const TRIES_MAX: i64 = 3;

const REFUSED: &str = "usage_spend_refused";
const OFF: &str = "usage_spend_off";
const UNCONFIRMED: &str = "usage_spend_unconfirmed";
const NONE_LEFT: &str = "usage_no_reset";
const UNKNOWN_COUNT: &str = "usage_reset_unknown";
const LIKELY_USED: &str = "usage_reset_likely_used";
const STORE: &str = "usage_spend_store";

/// The free resets one reply named.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Resets {
    pub count: u32,
    pub expires_ms: Option<u64>,
}

/// A count within range with its soonest end. Inputs: both. Output: the resets.
pub(super) fn held(count: u64, expires_ms: Option<u64>) -> Option<Resets> {
    let count = u32::try_from(count).ok()?;
    (u64::from(count) <= COUNT_MAX).then_some(Resets { count, expires_ms })
}

/// Whether the owner chose to have Claude free resets read.
pub(super) fn reads_claude(db: &Connection) -> bool {
    setting(db, "resets_source", "off")
        .is_ok_and(|source| matches!(source.as_str(), "through_claude_code" | "as_claude_code"))
}

/// Codex's count in its usage reply. Input: the reply. Output: it, none when not reported.
pub(super) fn codex_resets(body: &Value) -> Option<Resets> {
    let count = body["rate_limit_reset_credits"]["available_count"].as_u64()?;
    held(count, None)
}

/// Stores what a successful read said of an account's resets, no row for not reported, and
/// ends an open attempt that likely used one. Inputs: the read's transaction, the account,
/// the resets, when the read was asked and the time.
pub(super) fn keep(
    db: &Connection,
    account: i64,
    resets: Option<Resets>,
    asked_ms: u64,
    now_ms: u64,
) -> rusqlite::Result<()> {
    let Some(resets) = resets else {
        db.execute("DELETE FROM model_reset_counts WHERE account=?1", [account])?;
        return Ok(());
    };
    db.execute(
        "INSERT INTO model_reset_counts(account, count, expires_ms, read_ms) VALUES (?1,?2,?3,?4)
         ON CONFLICT(account) DO UPDATE SET count=excluded.count,
            expires_ms=excluded.expires_ms, read_ms=excluded.read_ms",
        params![
            account,
            resets.count,
            resets.expires_ms.map(|at| at as i64),
            asked_ms as i64
        ],
    )?;
    let used = db.execute(
        "UPDATE model_reset_spends SET state='settled', outcome=?2, settled_ms=?3
         WHERE account=?1 AND state IN ('unknown','queued') AND held>?4
         AND (sent_ms<?5 OR sent_ms>?3)",
        params![
            account,
            LIKELY_USED,
            now_ms as i64,
            resets.count,
            asked_ms as i64
        ],
    )?;
    if used > 0 {
        ask_again(db, account)?;
    }
    Ok(())
}

/// Has an account's limits read again as soon as may be.
fn ask_again(db: &Connection, account: i64) -> rusqlite::Result<()> {
    db.execute(
        "INSERT INTO model_limit_reads(account, asked) VALUES (?1, 1)
         ON CONFLICT(account) DO UPDATE SET asked=1",
        [account],
    )?;
    Ok(())
}

/// The stored value of one of the owner's choices, its default before a save.
fn setting(db: &Connection, key: &str, default: &str) -> rusqlite::Result<String> {
    let value: Option<String> = db
        .query_row(
            "SELECT value FROM model_settings WHERE key=?1",
            [key],
            |row| row.get(0),
        )
        .optional()?;
    Ok(value.unwrap_or_else(|| default.to_owned()))
}

/// Why the owner's choices do not allow an attempt of this origin now, none when they do.
fn barred(db: &Connection, origin: &str) -> rusqlite::Result<Option<&'static str>> {
    let confirm = setting(db, "spend_confirm", "confirm_each")?;
    Ok(match (confirm.as_str(), origin) {
        ("off", _) => Some(OFF),
        (_, "auto") => (!auto::chosen(db)?).then_some(UNCONFIRMED),
        (_, "confirmed") => None,
        ("one_click", "one_click") => None,
        _ => Some(UNCONFIRMED),
    })
}

/// What a press on an account would do.
enum Press {
    New,
    Again(i64),
    Waiting,
}

/// What a press would do by what is held now, the owner's choices aside. Inputs: the store
/// and the account. Output: it, or the fixed code of why nothing.
fn press(db: &Connection, account: i64) -> rusqlite::Result<Result<Press, &'static str>> {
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
fn went_down(now: Option<i64>, before: Option<i64>) -> bool {
    now.zip(before).is_some_and(|(now, before)| now < before)
}

/// A fresh attempt key: 122 random bits written as a version 4 UUID.
fn key() -> Option<String> {
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).ok()?;
    let marks: u128 = (0xF << 76) | (0x3 << 62);
    let version_and_variant: u128 = (0x4 << 76) | (0x2 << 62);
    let bits = u128::from_be_bytes(random) & !marks | version_and_variant;
    let mut text = format!("{bits:032x}");
    for at in [20, 16, 12, 8] {
        text.insert(at, '-');
    }
    Some(text)
}

/// Queues the owner's use of one reset: a new attempt, or the open one again with its own key.
/// A press while one waits or is out changes nothing. Inputs: the store, the account, how the
/// owner asked (`confirmed` or `one_click`) and the time.
///
/// # Errors
///
/// The fixed code of why nothing was queued.
pub(crate) fn request(
    db: &Connection,
    account: i64,
    how: &str,
    now_ms: u64,
) -> Result<(), &'static str> {
    if !matches!(how, "confirmed" | "one_click") {
        return Err(UNCONFIRMED);
    }
    let failed = |_: rusqlite::Error| STORE;
    if let Some(code) = barred(db, how).map_err(failed)? {
        return Err(code);
    }
    match press(db, account).map_err(failed)?? {
        Press::Waiting => return Ok(()),
        Press::Again(id) => db.execute(
            "UPDATE model_reset_spends SET state='queued', origin=?2, tries=0
             WHERE id=?1 AND state='unknown'",
            params![id, how],
        ),
        Press::New => db.execute(
            "INSERT INTO model_reset_spends(account, key, origin, state, requested_ms)
             VALUES (?1,?2,?3,'queued',?4)
             ON CONFLICT(account) WHERE state<>'settled' DO NOTHING",
            params![account, key().ok_or(STORE)?, how, now_ms as i64],
        ),
    }
    .map_err(failed)?;
    Ok(())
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

/// Closes what a stopped host left: nothing is sent again on its own, a sent attempt is
/// unknown and one that never left is dropped. Input: the store, before any send.
pub(super) fn recover(db: &Connection, now_ms: u64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE model_reset_spends SET state='unknown' WHERE state<>'settled'
         AND sent_ms IS NOT NULL",
        [],
    )?;
    db.execute(
        "UPDATE model_reset_spends SET state='settled', outcome='usage_spend_not_sent',
         settled_ms=?1 WHERE state='queued'",
        [now_ms as i64],
    )?;
    Ok(())
}

/// The oldest attempt waiting to be sent.
pub(super) fn queued(db: &Connection) -> rusqlite::Result<Option<i64>> {
    db.query_row(
        "SELECT id FROM model_reset_spends WHERE state='queued' ORDER BY id LIMIT 1",
        [],
        |row| row.get(0),
    )
    .optional()
}

/// The account a waiting attempt is for. Inputs: the store and the attempt. Output: it, none
/// when the attempt no longer waits.
pub(super) fn waiting(db: &Connection, id: i64) -> rusqlite::Result<Option<i64>> {
    let mut found = db.prepare_cached(
        "SELECT account FROM model_reset_spends WHERE state='queued' AND id=:attempt",
    )?;
    let mut accounts = found.query_map(&[(":attempt", &id)], |row| row.get(0))?;
    accounts.next().transpose()
}

/// An attempt this caller alone may send: its key and whether it left before.
pub(super) struct Claimed {
    key: String,
    resend: bool,
}

/// Closes an attempt with a code, inside the caller's write.
fn settle(db: &Connection, id: i64, outcome: &str, now_ms: u64) -> rusqlite::Result<()> {
    db.execute(
        "UPDATE model_reset_spends SET state='settled', outcome=?2, settled_ms=?3
         WHERE id=?1 AND state<>'settled'",
        params![id, outcome, now_ms as i64],
    )?;
    Ok(())
}

/// Ends a try that sent nothing: a first send closes with `code`, a resend stays open.
fn unsent(db: &Connection, id: i64, resend: bool, code: &str, now_ms: u64) -> rusqlite::Result<()> {
    if !resend {
        return settle(db, id, code, now_ms);
    }
    db.execute(
        "UPDATE model_reset_spends SET state='unknown' WHERE id=?1 AND state='queued'",
        [id],
    )?;
    Ok(())
}

/// A waiting attempt: key, origin, whether it left before, the count then and now, the pool
/// it was made for and its account.
type Waiting = (
    String,
    String,
    bool,
    Option<i64>,
    Option<i64>,
    Option<String>,
    i64,
);

/// Takes a waiting attempt to send it: in one write it checks the owner's choices as they are
/// now and marks it sent, with the end of the limit it is used on. Inputs: a writing connection, the attempt, the time and the accounts
/// read lately. Output: it, none when another has it or it may no longer leave.
pub(super) fn claim(
    db: &mut Connection,
    id: i64,
    now_ms: u64,
    fresh: &BTreeSet<i64>,
) -> rusqlite::Result<Option<Claimed>> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row: Option<Waiting> = tx
        .query_row(
            "SELECT s.key, s.origin, s.sent_ms IS NOT NULL, s.held, c.count, s.pool,
                    s.account
             FROM model_reset_spends s
             LEFT JOIN model_reset_counts c ON c.account=s.account
             WHERE s.id=?1 AND s.state='queued'",
            [id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((key, origin, resend, before, count, pool, account)) = row else {
        return Ok(None);
    };
    let ms = i64::try_from(now_ms).unwrap_or(i64::MAX);
    let held_back = match pool.filter(|_| origin == "auto") {
        Some(pool) => auto::held_back(&tx, id, &pool, account, auto::Now { ms, fresh })?,
        None => None,
    };
    let refused = match barred(&tx, &origin)? {
        Some(code) => Some(code),
        None if held_back.is_some() => held_back,
        None if resend => went_down(count, before).then_some(LIKELY_USED),
        None => match count {
            None => Some(UNKNOWN_COUNT),
            Some(0) => Some(NONE_LEFT),
            Some(_) => None,
        },
    };
    if let Some(code) = refused {
        unsent(&tx, id, resend, code, now_ms)?;
        tx.commit()?;
        return Ok(None);
    }
    let marked = tx.execute(
        "UPDATE model_reset_spends SET state='sent', sent_ms=?2, held=COALESCE(held, ?3),
            window_ms=COALESCE(window_ms, ?4)
         WHERE id=?1 AND state='queued'",
        params![id, ms, count, auto::window_end(&tx, account, ms)?],
    )?;
    tx.commit()?;
    Ok((marked == 1).then_some(Claimed { key, resend }))
}

/// Counts a try whose sign-in could not be read, so nothing left. Inputs: a writing
/// connection, the attempt and the time.
pub(super) fn not_signed_in(db: &mut Connection, id: i64, now_ms: u64) -> rusqlite::Result<()> {
    const CODE: &str = "usage_spend_not_signed_in";
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let row: Option<(bool, i64)> = tx
        .query_row(
            "SELECT sent_ms IS NOT NULL, tries FROM model_reset_spends
             WHERE id=?1 AND state='queued'",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match row {
        Some((false, tries)) if tries + 1 < TRIES_MAX => {
            tx.execute(
                "UPDATE model_reset_spends SET tries=?2 WHERE id=?1",
                params![id, tries + 1],
            )?;
        }
        Some((resend, _)) => unsent(&tx, id, resend, CODE, now_ms)?,
        None => {}
    }
    tx.commit()
}

/// The consume call beside the usage call, so a test's address serves both.
fn consume_url(usage: &str) -> Option<String> {
    let base = usage.strip_suffix("usage")?;
    Some(format!("{base}rate-limit-reset-credits/consume"))
}

/// Posts one consume call, the key as its `Idempotency-Key`. Inputs: the addresses, the
/// sign-in and the key. Output: the provider's definite word, or the fixed code of a reply
/// that names none.
pub(super) fn consume(
    endpoints: &Endpoints,
    sign_in: &UsageSignIn,
    claimed: &Claimed,
) -> Result<&'static str, &'static str> {
    const UNCLEAR: &str = "usage_outcome_unknown";
    let url = consume_url(&endpoints.codex).ok_or(UNCLEAR)?;
    let mut pieces = vec![
        Plain("url = \""),
        Escaped(&url),
        Plain("\"\ndata = \"{}\"\n"),
        Plain("header = \"Accept: application/json\"\nheader = \"User-Agent: CrazyAgent\"\n"),
        Plain("header = \"Content-Type: application/json\"\n"),
        Plain("header = \"Idempotency-Key: "),
        Escaped(&claimed.key),
        Plain("\"\nheader = \"Authorization: Bearer "),
        Escaped(&sign_in.token),
        Plain("\"\n"),
    ];
    if let Some(id) = &sign_in.account_id {
        pieces.extend([
            Plain("header = \"ChatGPT-Account-Id: "),
            Escaped(id),
            Plain("\"\n"),
        ]);
    }
    let config = sized(&pieces).ok_or(UNCLEAR)?;
    let reply = exchange(command(endpoints.loopback), config).map_err(|_| UNCLEAR)?;
    match reply.status {
        200..=299 => word(&reply.body).ok_or(UNCLEAR),
        401 | 403 => Err(LAPSED),
        429 => Err(RATE_LIMITED),
        400 | 404 | 409 => Err(REFUSED),
        _ => Err(UNCLEAR),
    }
}

/// The definite answers a consume reply may give.
const OUTCOMES: [&str; 4] = ["reset", "nothing_to_reset", "no_credit", "already_redeemed"];

/// The definite answer a consume reply names, whatever its letter case or word joins. Input:
/// the body. Output: it, none for anything else.
fn word(body: &[u8]) -> Option<&'static str> {
    let reply: Value = serde_json::from_slice(body).ok()?;
    let said = ["outcome", "result", "status"]
        .into_iter()
        .find_map(|field| reply[field].as_str())?
        .replace('_', "");
    OUTCOMES
        .into_iter()
        .find(|outcome| outcome.replace('_', "").eq_ignore_ascii_case(&said))
}

/// Records what a sent attempt got and asks for its account to be read again. A definite word
/// closes it; so does a first send's refusal, which cannot have used a reset. Anything else
/// leaves it unknown with its key. Inputs: a writing connection, the account, the attempt, the
/// claim and the answer.
pub(super) fn record(
    db: &mut Connection,
    account: i64,
    id: i64,
    claimed: &Claimed,
    answer: Result<&'static str, &'static str>,
) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match answer {
        Ok(outcome) => settle(&tx, id, outcome, now_ms())?,
        Err(code @ (REFUSED | LAPSED | RATE_LIMITED)) if !claimed.resend => {
            settle(&tx, id, code, now_ms())?;
        }
        Err(_) => {
            tx.execute(
                "UPDATE model_reset_spends SET state='unknown' WHERE id=?1 AND state='sent'",
                [id],
            )?;
        }
    }
    ask_again(&tx, account)?;
    tx.commit()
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
