//! Asks each signed-in subscription account's provider for its usage limits.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kernel_sandbox::egress::{BODY_BYTES_MAX, ExchangeError, Reply, exchange};
use kernel_security::secret::Piece::{Escaped, Plain};
use kernel_security::secret::sized;
use kernel_storage::StorageError;
use rusqlite::{Connection, TransactionBehavior, params};
use sdk::generated::model::{self, ModelChanged};
use sdk::generated::model_store::ResetRow;
use serde_json::Value;

use crate::agents::{STORED_SIGN_IN, SignInRecord, UsageSignIn, sign_in_home, usage_sign_in};
use crate::model_rows::POLLED;
use crate::model_rows::record::{Reading, Span, observe};
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;
use crate::workflow_host;

pub(crate) mod spend;
#[cfg(test)]
mod tests;

/// How long after one ask of an account the next one is due.
const EVERY: Duration = Duration::from_secs(10 * 60);

/// The longest wait a provider's rate limits grow an account's interval to.
pub(crate) const SLOWEST: Duration = Duration::from_secs(60 * 60);

/// The shortest time between two sends for one account, by itself or on request.
const GAP: Duration = Duration::from_secs(60);

/// How long after the host starts the first account is asked.
const START: Duration = Duration::from_secs(30);

/// The pause between two looks. One look asks for at most one account.
const STEP: Duration = Duration::from_secs(5);

/// How old a reading may be for the owner's rule to act on it: one turn and the time an ask
/// may wait for its place in it.
const FRESH: Duration = Duration::from_secs(15 * 60);

/// The most asks unanswered at once.
const ASKING_MAX: usize = 4;

/// The most body bytes of a usage reply.
const REPLY_BYTES_MAX: usize = 256 * 1024;

/// The latest reset a reply may name, the end of the year 9999.
const RESET_MS_MAX: u64 = 253_402_300_799_000;

const FIVE_HOUR_SECONDS: u64 = 5 * 60 * 60;
const WEEK_SECONDS: u64 = 7 * 24 * 60 * 60;

const LAPSED: &str = "usage_sign_in_lapsed";
const RATE_LIMITED: &str = "usage_rate_limited";
const FAILED: &str = "usage_poll_failed";
const UNREACHABLE: &str = "usage_unreachable";
const INVALID: &str = "usage_reply_invalid";

/// The provider of a subscription account.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Provider {
    Claude,
    Codex,
}

/// Where each provider's usage call goes.
struct Endpoints {
    claude: String,
    codex: String,
    loopback: bool,
}

impl Endpoints {
    /// The providers' own fixed addresses, which nothing a user or a reply says can change.
    fn providers() -> Self {
        Self {
            claude: "https://api.anthropic.com/api/oauth/usage".to_owned(),
            codex: "https://chatgpt.com/backend-api/wham/usage".to_owned(),
            loopback: false,
        }
    }
}

/// One window a reply named.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Window {
    used_percent: f64,
    resets_at_ms: Option<u64>,
}

/// The windows of one reply, at least one of them named, and its free resets.
#[derive(Debug, PartialEq)]
struct Usage {
    five_hour: Option<Window>,
    weekly: Option<Window>,
    resets: Option<spend::Resets>,
}

impl Usage {
    fn named(five_hour: Option<Window>, weekly: Option<Window>) -> Option<Self> {
        (five_hour.is_some() || weekly.is_some()).then_some(Self {
            five_hour,
            weekly,
            resets: None,
        })
    }
}

/// A used share held to 0 through 100. Input: the reply's value. Output: it, none for no number.
fn share(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|used| used.is_finite())
        .map(|used| used.clamp(0.0, 100.0))
}

/// The milliseconds since the epoch of an RFC 3339 time. Input: the text, such as
/// `2026-01-02T03:04:05.6+01:00`. Output: the time, none for any other text.
fn rfc3339_ms(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if !text.is_ascii() || bytes.len() < 20 {
        return None;
    }
    let number = |from: usize, to: usize| -> Option<i64> {
        let digits = text.get(from..to)?;
        digits
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| digits.parse().ok())?
    };
    let marks = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if marks.iter().any(|(at, mark)| bytes[*at] != *mark) {
        return None;
    }
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let mut rest = &text[19..];
    if let Some(fraction) = rest.strip_prefix('.') {
        rest = fraction.trim_start_matches(|digit: char| digit.is_ascii_digit());
    }
    let offset = match rest {
        "Z" => 0,
        _ if rest.len() == 6 && rest.as_bytes()[3] == b':' => {
            let sign = match rest.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let at = text.len() - 6;
            sign * (number(at + 1, at + 3)? * 3600 + number(at + 4, at + 6)? * 60)
        }
        _ => return None,
    };
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let of_era = shifted - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    u64::try_from(seconds).ok()?.checked_mul(1000)
}

/// A reset time within range. Input: it. Output: it, or none for one out of range.
fn in_range(at_ms: u64) -> Option<u64> {
    (1..=RESET_MS_MAX).contains(&at_ms).then_some(at_ms)
}

/// One of Claude's windows: null or absent for none. Input: the value. Output: the window,
/// or an error for any other shape.
fn claude_window(value: &Value) -> Result<Option<Window>, ()> {
    if value.is_null() {
        return Ok(None);
    }
    let used_percent = share(&value["utilization"]).ok_or(())?;
    let resets = &value["resets_at"];
    let resets_at_ms = if resets.is_null() {
        None
    } else {
        Some(claude_reset(resets).ok_or(())?)
    };
    Ok(Some(Window {
        used_percent,
        resets_at_ms,
    }))
}

/// Claude's reset time: an RFC 3339 text or whole seconds since the epoch, in range.
fn claude_reset(value: &Value) -> Option<u64> {
    let at_ms = match value.as_str() {
        Some(text) => rfc3339_ms(text),
        None => value.as_u64().and_then(|seconds| seconds.checked_mul(1000)),
    };
    at_ms.and_then(in_range)
}

/// Claude's usage reply: `five_hour` and `seven_day`, each with `utilization` and
/// `resets_at`. Input: the body. Output: the windows, none for any other shape.
fn parse_claude(body: &[u8]) -> Option<Usage> {
    let value: Value = serde_json::from_slice(body).ok()?;
    Usage::named(
        claude_window(&value["five_hour"]).ok()?,
        claude_window(&value["seven_day"]).ok()?,
    )
}

/// Codex's usage reply: `rate_limit` with a primary and a secondary window, each placed by
/// its `limit_window_seconds`, else by its position. Inputs: the body and the time. Output:
/// the windows, none for any other shape or a window of any other length.
fn parse_codex(body: &[u8], now_ms: u64) -> Option<Usage> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let limits = value["rate_limit"].as_object()?;
    let (mut five_hour, mut weekly) = (None, None);
    for (key, by_position) in [
        ("primary_window", FIVE_HOUR_SECONDS),
        ("secondary_window", WEEK_SECONDS),
    ] {
        let Some(window) = limits.get(key).filter(|window| !window.is_null()) else {
            continue;
        };
        let after = |seconds: u64| seconds.checked_mul(1000)?.checked_add(now_ms);
        let resets_at_ms = match (&window["reset_at"], &window["reset_after_seconds"]) {
            (Value::Null, Value::Null) => None,
            (Value::Null, seconds) => Some(seconds.as_u64().and_then(after).and_then(in_range)?),
            (seconds, _) => Some(
                seconds
                    .as_u64()
                    .and_then(|seconds| seconds.checked_mul(1000))
                    .and_then(in_range)?,
            ),
        };
        let read = Window {
            used_percent: share(&window["used_percent"])?,
            resets_at_ms,
        };
        let length = match &window["limit_window_seconds"] {
            Value::Null => by_position,
            seconds => seconds.as_u64()?,
        };
        match length {
            FIVE_HOUR_SECONDS => five_hour = Some(read),
            WEEK_SECONDS => weekly = Some(read),
            _ => return None,
        }
    }
    Usage::named(five_hour, weekly).map(|usage| Usage {
        resets: spend::codex_resets(&value),
        ..usage
    })
}

/// The curl command of one ask: no `.curlrc`, no redirect, one scheme, bounded time, an
/// empty environment and the request only on stdin. Input: whether the address is a test's
/// loopback one, which alone allows plain http. Output: the command.
fn command(loopback: bool) -> Command {
    let mut command = Command::new("/usr/bin/curl");
    command
        .arg("-q")
        .args(["--silent", "--globoff"])
        .args(["--proto", if loopback { "=http" } else { "=https" }])
        .args(["--max-redirs", "0"])
        .args(["--connect-timeout", "10"])
        .args(["--max-time", "20"])
        .args(["--max-filesize", &BODY_BYTES_MAX.to_string()])
        .args(["--write-out", "\n%header{x-oauth-scopes}\n%{http_code}"])
        .args(["--config", "-"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// Sends one signed-in GET. Inputs: the addresses, the provider, the sign-in, the address
/// and the `User-Agent`. Output: the reply, or the fixed code of why there is none.
fn get(
    endpoints: &Endpoints,
    provider: Provider,
    sign_in: &UsageSignIn,
    url: &str,
    agent: &str,
) -> Result<Reply, &'static str> {
    let mut pieces = vec![
        Plain("url = \""),
        Escaped(url),
        Plain("\"\nheader = \"Accept: application/json\"\nheader = \"User-Agent: "),
        Escaped(agent),
        Plain("\"\nheader = \"Authorization: Bearer "),
        Escaped(&sign_in.token),
        Plain("\"\n"),
    ];
    match (provider, &sign_in.account_id) {
        (Provider::Claude, _) => {
            pieces.push(Plain("header = \"anthropic-beta: oauth-2025-04-20\"\n"));
        }
        (Provider::Codex, Some(id)) => pieces.extend([
            Plain("header = \"ChatGPT-Account-Id: "),
            Escaped(id),
            Plain("\"\n"),
        ]),
        (Provider::Codex, None) => {}
    }
    let config = sized(&pieces).ok_or(FAILED)?;
    exchange(command(endpoints.loopback), config).map_err(|error| match error {
        ExchangeError::Unreachable => UNREACHABLE,
        ExchangeError::ReplyInvalid => INVALID,
    })
}

/// Makes one usage call. Inputs: the addresses, the provider, the sign-in and the time.
/// Output: the windows, or the fixed code of why there are none.
fn ask(
    endpoints: &Endpoints,
    provider: Provider,
    sign_in: &UsageSignIn,
    now_ms: u64,
) -> Result<Usage, &'static str> {
    let url = match provider {
        Provider::Claude => &endpoints.claude,
        Provider::Codex => &endpoints.codex,
    };
    let reply = get(endpoints, provider, sign_in, url, "CrazyAgent")?;
    match reply.status {
        200 => {}
        401 | 403 => return Err(LAPSED),
        429 => return Err(RATE_LIMITED),
        _ => return Err(FAILED),
    }
    if reply.body.len() > REPLY_BYTES_MAX {
        return Err(INVALID);
    }
    match provider {
        Provider::Claude => parse_claude(&reply.body),
        Provider::Codex => parse_codex(&reply.body, now_ms),
    }
    .ok_or(INVALID)
}

/// The reasons Claude gives an ineligible account that mean it holds no reset.
const NONE_HELD: [&str; 4] = ["no_grant", "seat", "tenure", "tier"];

/// How Claude Code names itself on the call that lists its free resets.
const CLAUDE_CODE_AGENT: &str = "claude-cli/2.1.322 (external, cli)";

/// Asks Claude for its free resets as Claude Code does. Inputs: the addresses, the sign-in
/// and the time. Output: them, none when the call or its reply leaves them unknown.
fn ask_claude_resets(
    endpoints: &Endpoints,
    sign_in: &UsageSignIn,
    now_ms: u64,
) -> Option<spend::Resets> {
    let url = format!("{}?cedar_ember=1&skip_spend=1", endpoints.claude);
    let reply = get(
        endpoints,
        Provider::Claude,
        sign_in,
        &url,
        CLAUDE_CODE_AGENT,
    )
    .ok()?;
    if reply.status != 200 || reply.body.len() > REPLY_BYTES_MAX {
        return None;
    }
    claude_resets(&reply.body, now_ms)
}

/// The resets one grant still offers and when they end: none left once paused or ended.
/// Inputs: the grant and the time. Output: both, none for a shape that cannot be read.
fn grant(value: &Value, now_ms: u64) -> Option<(u64, Option<u64>)> {
    let left = value["resets_left"].as_u64()?;
    let paused = match &value["paused"] {
        Value::Null => false,
        paused => paused.as_bool()?,
    };
    let ends_ms = match &value["ends_at"] {
        Value::Null => None,
        ends => Some(rfc3339_ms(ends.as_str()?)?),
    };
    let over = paused || ends_ms.is_some_and(|ends| ends <= now_ms);
    Some(match over || left == 0 {
        true => (0, None),
        false => (left, ends_ms),
    })
}

/// Claude's reply that lists free resets. Inputs: the body and the time. Output: how many are
/// held and the soonest end, none when the reply does not say.
fn claude_resets(body: &[u8], now_ms: u64) -> Option<spend::Resets> {
    let reply: Value = serde_json::from_slice(body).ok()?;
    let offer = &reply["cedar_ember"];
    if !offer["eligible"].as_bool()? {
        let why = offer["ineligible_reason"].as_str()?;
        return spend::held(0, None).filter(|_| NONE_HELD.contains(&why));
    }
    let mut count = 0_u64;
    let mut soonest: Option<u64> = None;
    for value in offer["grants"].as_array()? {
        let (left, ends_ms) = grant(value, now_ms)?;
        count = count.checked_add(left)?;
        soonest = soonest.into_iter().chain(ends_ms).min();
    }
    spend::held(count, soonest)
}

/// The wall clock in milliseconds since the epoch.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Stores what one ask got and when, for an account still signed in. A reading fills the polled
/// windows and the windows the page shows, and takes the place of a manual reset time that
/// has passed; a failure stores only its code and the time of the try. Inputs: a writing
/// connection, the account, the outcome, when it was asked and the time.
///
/// # Errors
///
/// `host_limits_store`.
fn keep(
    db: &mut Connection,
    account: i64,
    outcome: &Result<Usage, &'static str>,
    asked_ms: u64,
    now_ms: u64,
) -> Result<(), StorageError> {
    let failed = |_: rusqlite::Error| StorageError("host_limits_store".to_owned());
    const SIGNED_IN: &str =
        "FROM model_accounts WHERE seq=?1 AND method='subscription' AND signed_in=1";
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(failed)?;
    tx.execute(
        &format!(
            "INSERT INTO model_limit_reads(account, tried_ms, read_ms)
             SELECT seq, ?2, ?3 {SIGNED_IN}
             ON CONFLICT(account) DO UPDATE SET tried_ms=excluded.tried_ms,
                read_ms=COALESCE(excluded.read_ms, read_ms), asked=0"
        ),
        params![
            account,
            now_ms as i64,
            outcome.as_ref().ok().map(|_| now_ms as i64)
        ],
    )
    .map_err(failed)?;
    let usage = match outcome {
        Ok(usage) => usage,
        Err(code) => {
            tx.execute(
                &format!(
                    "INSERT INTO model_limit_polls(account, code) SELECT seq, ?2 {SIGNED_IN}
                     ON CONFLICT(account) DO UPDATE SET code=excluded.code"
                ),
                params![account, code],
            )
            .map_err(failed)?;
            return tx.commit().map_err(failed);
        }
    };
    let part = |window: Option<Window>| {
        (
            window.map(|window| window.used_percent),
            window.and_then(|window| window.resets_at_ms),
        )
    };
    let (five_used, five_resets) = part(usage.five_hour);
    let (week_used, week_resets) = part(usage.weekly);
    let held = tx
        .execute(
            &format!(
                "INSERT INTO model_limit_polls
             SELECT seq, ?2, ?3, ?4, ?5, NULL {SIGNED_IN}
             ON CONFLICT(account) DO UPDATE SET five_used=excluded.five_used,
                five_resets=excluded.five_resets, week_used=excluded.week_used,
                week_resets=excluded.week_resets, code=NULL"
            ),
            params![
                account,
                five_used,
                five_resets.map(|at| at as i64),
                week_used,
                week_resets.map(|at| at as i64)
            ],
        )
        .map_err(failed)?;
    if held == 0 {
        return Ok(());
    }
    spend::keep(&tx, account, usage.resets, asked_ms, now_ms).map_err(failed)?;
    let windows = [
        (Span::FiveHour, usage.five_hour, "five_reset_override"),
        (Span::Week, usage.weekly, "week_reset_override"),
    ];
    for (span, window, column) in windows {
        let Some(window) = window else { continue };
        let reading = Reading {
            span,
            used_percent: Some(window.used_percent),
            resets_at_ms: window.resets_at_ms,
        };
        observe(&tx, account, &reading)?;
        tx.execute(
            &format!("UPDATE model_accounts SET {column}=NULL WHERE seq=?1 AND {column}<=?2"),
            params![account, now_ms as i64],
        )
        .map_err(failed)?;
    }
    tx.commit().map_err(failed)
}

/// What an ask's thread needs.
struct Source {
    state_root: PathBuf,
    endpoints: Endpoints,
    record: SignInRecord,
    serving: Arc<Serving>,
    read: Mutex<BTreeMap<i64, Instant>>,
}

impl Source {
    /// The accounts this host run read within [`FRESH`] of a time, by a clock nobody can set
    /// back. Input: the time. Output: them.
    fn fresh(&self, now: Instant) -> BTreeSet<i64> {
        let read = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        read.iter()
            .filter(|(_, at)| now.saturating_duration_since(**at) <= FRESH)
            .map(|(account, _)| *account)
            .collect()
    }

    /// Reads the account's sign-in, asks its provider and stores the outcome, holding no
    /// store connection until the answer is in. Inputs: the account and its provider.
    /// Output: the failure's code, none for a reading.
    fn poll(&self, account: i64, provider: Provider) -> Option<&'static str> {
        let (harness, codex) = match provider {
            Provider::Claude => ("claude-code", false),
            Provider::Codex => ("codex", true),
        };
        let number = u64::try_from(account).unwrap_or_default();
        let home = sign_in_home(&self.state_root, harness, number);
        let (asked_ms, asked) = (now_ms(), Instant::now());
        let outcome = usage_sign_in(&home, codex, self.record).and_then(|sign_in| {
            let mut usage = ask(&self.endpoints, provider, &sign_in, asked_ms)?;
            if provider == Provider::Claude && self.reads_claude_resets() {
                usage.resets = ask_claude_resets(&self.endpoints, &sign_in, asked_ms);
            }
            Ok(usage)
        });
        if self.serving.is_on() {
            let kept = store::open(&self.state_root)
                .map_err(|_| ())
                .and_then(|mut db| {
                    keep(&mut db, account, &outcome, asked_ms, now_ms()).map_err(|_| ())
                });
            if kept.is_err() {
                eprintln!("host_limits_not_kept");
            } else if outcome.is_ok() {
                let mut read = self.read.lock().unwrap_or_else(PoisonError::into_inner);
                read.insert(account, asked);
            }
        }
        outcome.err()
    }

    /// Whether the owner chose a source for Claude free resets; off until they do.
    fn reads_claude_resets(&self) -> bool {
        store::reader(&self.state_root).is_ok_and(|db| spend::reads_claude(&db))
    }

    /// Sends one waiting reset attempt, holding no store connection while the request is out.
    /// Input: the attempt.
    fn spend(&self, id: i64) {
        if self.send(id).is_none() {
            eprintln!("host_spend_not_kept");
        }
    }

    fn send(&self, id: i64) -> Option<()> {
        let db = store::open(&self.state_root).ok()?;
        let Some(account) = spend::waiting(&db, id).ok()? else {
            return Some(());
        };
        drop(db);
        let number = u64::try_from(account).ok()?;
        let home = sign_in_home(&self.state_root, "codex", number);
        let sign_in = usage_sign_in(&home, true, self.record);
        if !self.serving.is_on() {
            return Some(());
        }
        let mut db = store::open(&self.state_root).ok()?;
        let Ok(sign_in) = sign_in else {
            return spend::not_signed_in(&mut db, id, now_ms()).ok();
        };
        let Some(claimed) =
            spend::claim(&mut db, id, now_ms(), &self.fresh(Instant::now())).ok()?
        else {
            return Some(());
        };
        drop(db);
        let answer = spend::consume(&self.endpoints, &sign_in, &claimed);
        let mut db = store::open(&self.state_root).ok()?;
        spend::record(&mut db, account, id, &claimed, answer).ok()
    }
}

/// When one account is asked next.
struct Slot {
    due: Duration,
    limited: u32,
    asking: bool,
}

/// Which account is asked when, on a clock that starts at zero.
#[derive(Default)]
struct Schedule {
    slots: BTreeMap<i64, Slot>,
    held: BTreeSet<i64>,
}

impl Schedule {
    /// Takes the account to ask now: of the listed ones that are due and not being asked,
    /// the one due longest. An account that is no longer listed is forgotten, so it is due
    /// at once when it comes back. Inputs: the listed accounts and the time. Output: it.
    fn next(&mut self, listed: &[i64], now: Duration) -> Option<i64> {
        self.slots
            .retain(|account, slot| slot.asking || listed.contains(account));
        for account in listed {
            self.slots.entry(*account).or_insert(Slot {
                due: now,
                limited: 0,
                asking: false,
            });
        }
        if self.slots.values().filter(|slot| slot.asking).count() >= ASKING_MAX {
            return None;
        }
        let (account, slot) = self
            .slots
            .iter_mut()
            .filter(|(account, slot)| {
                !slot.asking && slot.due <= now && !self.held.contains(account)
            })
            .min_by_key(|(_, slot)| slot.due)?;
        slot.asking = true;
        Some(*account)
    }

    /// Sets an asked account's next turn, twice as far off after each rate limit in a row.
    /// Inputs: the account, whether its provider limited the rate, and the time. Output: the
    /// wait, none for an account not listed.
    fn done(&mut self, account: i64, limited: bool, now: Duration) -> Option<Duration> {
        let slot = self.slots.get_mut(&account)?;
        slot.limited = if limited { slot.limited.min(8) + 1 } else { 0 };
        slot.asking = false;
        let wait = (EVERY * 2_u32.pow(slot.limited)).min(SLOWEST);
        slot.due = now + wait;
        Some(wait)
    }

    /// Makes a listed account due now. Inputs: the account and the time.
    fn hurry(&mut self, account: i64, now: Duration) {
        if let Some(slot) = self.slots.get_mut(&account) {
            slot.due = slot.due.min(now);
        }
    }
}

/// Every account's window readings, the sums of all recorded usage, each account's last
/// try with its code and each account's resets, for telling whether one changed.
type Seen = (Readings, [f64; 6], Tries, Vec<ResetRow>);

/// Each account's last try and its failure's code.
type Tries = Vec<(i64, Option<i64>, Option<String>)>;

/// Every account's window readings.
type Readings = Vec<(i64, [Option<f64>; 10])>;

/// Reads what the pages show of accounts and usage. Input: a reading connection. Output: it.
fn shown(db: &Connection) -> rusqlite::Result<Seen> {
    let usage = db.query_row(
        "SELECT CAST(COUNT(*) AS REAL), total(input), total(output), total(cache_read),
                total(cache_write), total(cost_nanos)
         FROM model_usage",
        [],
        |row| {
            let mut sums = [0.0; 6];
            for (at, sum) in sums.iter_mut().enumerate() {
                *sum = row.get(at)?;
            }
            Ok(sums)
        },
    )?;
    Ok((readings(db)?, usage, tries(db)?, spend::rows(db)?))
}

/// Reads each account's last try. Input: a reading connection. Output: them.
fn tries(db: &Connection) -> rusqlite::Result<Tries> {
    let mut statement = db.prepare(
        "SELECT r.account, r.tried_ms, p.code FROM model_limit_reads r
         LEFT JOIN model_limit_polls p ON p.account=r.account ORDER BY r.account",
    )?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    rows.collect()
}

/// Reads every account's window readings. Input: a reading connection. Output: them.
fn readings(db: &Connection) -> rusqlite::Result<Readings> {
    let mut statement = db.prepare(
        "SELECT a.seq, a.five_used, a.five_resets, a.week_used, a.week_resets,
                p.five_used, p.five_resets, p.week_used, p.week_resets,
                a.five_reset_override, a.week_reset_override
         FROM model_accounts a LEFT JOIN model_limit_polls p ON p.account=a.seq
         WHERE COALESCE(a.five_used, a.week_used, p.five_used, p.week_used) IS NOT NULL
         ORDER BY a.seq",
    )?;
    let rows = statement.query_map([], |row| {
        let mut values = [None; 10];
        for (at, value) in values.iter_mut().enumerate() {
            *value = row.get(at + 1)?;
        }
        Ok((row.get(0)?, values))
    })?;
    rows.collect()
}

/// One account to ask: its provider, the earliest wall time to send and whether a read was
/// requested.
struct Listed {
    provider: Provider,
    next_ms: u64,
    asked: bool,
}

/// The accounts to ask: the signed-in subscription ones of a provider with a usage call.
/// Input: a reading connection. Output: them.
fn accounts(db: &Connection) -> rusqlite::Result<BTreeMap<i64, Listed>> {
    let mut statement = db.prepare(&format!(
        "SELECT a.seq, a.provider='chatgpt', COALESCE(r.next_ms,0), COALESCE(r.asked,0)
         FROM model_accounts a LEFT JOIN model_limit_reads r ON r.account=a.seq
         WHERE {POLLED}"
    ))?;
    let rows = statement.query_map([], |row| {
        let provider = if row.get(1)? {
            Provider::Codex
        } else {
            Provider::Claude
        };
        let next_ms = u64::try_from(row.get::<_, i64>(2)?).unwrap_or_default();
        let listed = Listed {
            provider,
            next_ms,
            asked: row.get(3)?,
        };
        Ok((row.get(0)?, listed))
    })?;
    rows.collect()
}

/// Whether a wall time to send at is still ahead. One further off than twice the slowest
/// wait comes from a clock set back and does not count. Inputs: it and now. Output: the
/// answer.
fn ahead(next_ms: u64, now_ms: u64) -> bool {
    next_ms > now_ms && u128::from(next_ms - now_ms) <= 2 * SLOWEST.as_millis()
}

/// Stores the earliest wall time an account may be sent for, never one before the time
/// held when `longer`. Inputs: a writing connection, the account, the time and `longer`.
/// Output: whether it was stored.
fn hold(db: &Connection, account: i64, next_ms: u64, longer: bool) -> bool {
    let next = if longer {
        "MAX(next_ms, excluded.next_ms)"
    } else {
        "excluded.next_ms"
    };
    db.execute(
        &format!(
            "INSERT INTO model_limit_reads(account, next_ms) VALUES (?1, ?2)
             ON CONFLICT(account) DO UPDATE SET next_ms={next}"
        ),
        params![account, next_ms as i64],
    )
    .is_ok()
}

/// The host's look at its accounts: it asks the ones due and tells open pages of a changed
/// reading or usage, whether an ask or a running agent stored it.
struct Poller {
    source: Arc<Source>,
    reader: Connection,
    writer: Connection,
    switches: HostSwitches,
    schedule: Schedule,
    seen: Seen,
    done: (Sender<Answer>, Receiver<Answer>),
    spending: Option<JoinHandle<()>>,
}

/// An ask that ended: the account and its failure's code.
type Answer = (i64, Option<&'static str>);

impl Poller {
    /// A poller over the host's store, which takes what it holds now as told.
    /// Input: what an ask needs. Output: it, or a fixed code.
    fn open(source: Source) -> Result<Self, &'static str> {
        const CLOSED: &str = "host_limits_store";
        let writer = store::open(&source.state_root).map_err(|_| CLOSED)?;
        let reader = store::reader(&source.state_root).map_err(|_| CLOSED)?;
        spend::recover(&writer, now_ms()).map_err(|_| CLOSED)?;
        let seen = shown(&reader).map_err(|_| CLOSED)?;
        Ok(Self {
            switches: HostSwitches::load(&writer),
            source: Arc::new(source),
            reader,
            writer,
            schedule: Schedule::default(),
            seen,
            done: channel(),
            spending: None,
        })
    }

    /// Emits `ModelChanged` when a reading or the recorded usage differs from the last one
    /// told.
    fn tell(&mut self) {
        let Ok(now) = shown(&self.reader) else {
            return;
        };
        if now == self.seen {
            return;
        }
        let told = workflow_host::write_as(
            crate::model_rows::PLUGIN,
            &mut self.writer,
            &self.switches,
            &self.source.serving,
            &model::RENAME,
            |host| model::emit_model_changed(host, &ModelChanged { changed: true }),
        );
        match told {
            Ok(()) => self.seen = now,
            Err(refusal) => eprintln!("host_limits_not_told {refusal:?}"),
        }
    }

    /// Starts the oldest waiting reset attempt on a thread of its own, one at a time. Output:
    /// that thread's handle when one started.
    fn send_next(&mut self) -> Option<JoinHandle<()>> {
        if self
            .spending
            .as_ref()
            .is_some_and(|sent| !sent.is_finished())
        {
            return None;
        }
        let id = spend::queued(&self.reader).ok()??;
        let source = Arc::clone(&self.source);
        std::thread::Builder::new()
            .name("host-reset-spend".to_owned())
            .spawn(move || source.spend(id))
            .ok()
    }

    /// One look: takes in the asks that ended, tells of a change and starts at most
    /// one due ask on a thread of its own. Input: the time since the poller started. Output:
    /// that thread.
    fn step(&mut self, now: Duration) -> Option<JoinHandle<()>> {
        while let Ok((account, code)) = self.done.1.try_recv() {
            let limited = code == Some(RATE_LIMITED);
            let wait = self.schedule.done(account, limited, now);
            if let Some(wait) = wait.filter(|_| limited) {
                let until = now_ms().saturating_add(wait.as_millis() as u64);
                if !hold(&self.writer, account, until, true) {
                    eprintln!("host_limits_not_kept");
                }
            }
        }
        let fresh = self.source.fresh(Instant::now());
        if spend::auto(&mut self.writer, now_ms(), &fresh).is_err() {
            eprintln!("host_spend_not_kept");
        }
        self.tell();
        let listed = accounts(&self.reader).ok()?;
        let ids: Vec<i64> = listed.keys().copied().collect();
        let wall = now_ms();
        self.schedule.held = listed
            .iter()
            .filter(|(_, listed)| ahead(listed.next_ms, wall))
            .map(|(account, _)| *account)
            .collect();
        for (account, _) in listed.iter().filter(|(_, listed)| listed.asked) {
            self.schedule.hurry(*account, now);
        }
        let account = self.schedule.next(&ids, now)?;
        let provider = listed.get(&account)?.provider;
        if !hold(&self.writer, account, wall + GAP.as_millis() as u64, false) {
            self.schedule.done(account, false, now);
            return None;
        }
        let source = Arc::clone(&self.source);
        let done = self.done.0.clone();
        let asked = std::thread::Builder::new()
            .name("host-limit-ask".to_owned())
            .spawn(move || {
                let _ = done.send((account, source.poll(account, provider)));
            });
        if asked.is_err() {
            self.schedule.done(account, false, now);
        }
        asked.ok()
    }
}

/// Looks every `every`, the first time after `start`, until the host stops. Inputs: the
/// poller and both waits.
fn run(mut poller: Poller, start: Duration, every: Duration) {
    let serving = Arc::clone(&poller.source.serving);
    let started = Instant::now();
    let mut wait = start;
    while serving.wait(wait) {
        if let Some(sent) = poller.send_next() {
            poller.spending = Some(sent);
        }
        drop(poller.step(started.elapsed()));
        wait = every;
    }
}

/// Starts the limit polls on a thread of their own, which ends when the host stops. Inputs:
/// the state folder and the serving flag. Output: the thread, or none when the store cannot
/// be opened, which is printed.
pub(crate) fn spawn(
    state_root: &Path,
    serving: &Arc<Serving>,
    switches: &HostSwitches,
) -> Option<JoinHandle<()>> {
    let source = Source {
        state_root: state_root.to_path_buf(),
        endpoints: Endpoints::providers(),
        record: STORED_SIGN_IN,
        serving: Arc::clone(serving),
        read: Mutex::default(),
    };
    Poller::open(source)
        .map(|poller| Poller {
            switches: switches.clone(),
            ..poller
        })
        .and_then(|poller| {
            std::thread::Builder::new()
                .name("host-limits".to_owned())
                .spawn(move || run(poller, START, STEP))
                .map_err(|_| "host_limits_thread")
        })
        .inspect_err(|error| eprintln!("host_limits_unavailable {error}"))
        .ok()
}
