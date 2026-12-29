use kernel_storage::StorageError;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use super::prices;

const HOUR_MS: u64 = 3_600_000;
/// The longest model name kept.
const MODEL_BYTES_MAX: usize = 128;

/// The longest output line read. A longer one is left out.
const LINE_BYTES_MAX: usize = 1 << 20;
/// The most models one report is counted for.
const MODELS_MAX: usize = 32;
/// The most tokens of one kind one report may claim.
const TOKENS_MAX: u64 = 1_000_000_000;
/// The most nanodollars one report may claim.
const COST_NANOS_MAX: u64 = 1_000_000_000_000_000;
/// The longest session, run or project name kept.
const NAME_BYTES_MAX: usize = 128;
const FIVE_HOUR_MS: u64 = 5 * HOUR_MS;
const WEEK_MS: u64 = 7 * 24 * HOUR_MS;

/// The agent run one piece of harness output came from. Everything here is the host's own:
/// the account it picked, the agent's project, a name that is stable for the run and the
/// model the run was started with.
pub struct RunSource<'a> {
    pub account: u64,
    pub project: &'a str,
    pub run: &'a str,
    pub model: Option<&'a str>,
}

/// Fresh input, output, cache reads, cache writes and nanodollars.
type Counts = [u64; 5];

/// One cumulative or single-call report: `item` names it within its session, so reading it
/// again counts only what it grew by.
struct Report {
    session: String,
    item: String,
    model: String,
    counts: Counts,
}

/// Which limit window of an account a reading is about.
#[derive(Clone, Copy)]
pub(crate) enum Span {
    FiveHour,
    Week,
}

pub(crate) struct Reading {
    pub span: Span,
    pub used_percent: Option<f64>,
    pub resets_at_ms: Option<u64>,
}

/// What the lines read so far settled for a Codex record.
#[derive(Default)]
struct Codex {
    model: String,
    usage_records: bool,
}

/// Counts the token use, cost and limit windows that a harness's output reports for one
/// agent run. Claude Code `stream-json` lines and Codex rollout lines are read; every other
/// line is left out. The call is safe to repeat: pass any run of whole lines, overlapping
/// earlier calls or not, and each report is counted once. A trailing part line is left out.
/// Codex output is read from the start of the run, where its model is named. Inputs: the
/// store's writer, the time now in milliseconds, the run and its output.
///
/// # Errors
///
/// `usage_source_invalid`, `usage_account_unknown` or `usage_record_failed`, and then
/// nothing of this call is kept.
pub fn record_output(
    db: &Connection,
    now_ms: u64,
    source: &RunSource<'_>,
    output: &[u8],
) -> Result<(), StorageError> {
    recorded(db, now_ms, source, Shape::Output, output)
}

/// Counts the token use and cost that the lines of Claude Code's transcripts report for one
/// agent run, each message once however often, under whichever account and in whichever
/// file its lines appear. Only `assistant` lines are read. A trailing part line is left out. Inputs: the
/// store's writer, the time now in milliseconds, the run and whole lines.
///
/// # Errors
///
/// As [`record_output`].
pub fn record_transcript(
    db: &Connection,
    now_ms: u64,
    source: &RunSource<'_>,
    lines: &[u8],
) -> Result<(), StorageError> {
    recorded(db, now_ms, source, Shape::Transcript, lines)
}

/// Where the lines to count came from, which decides how they are read.
#[derive(Clone, Copy)]
enum Shape {
    Output,
    Transcript,
}

fn recorded(
    db: &Connection,
    now_ms: u64,
    source: &RunSource<'_>,
    shape: Shape,
    output: &[u8],
) -> Result<(), StorageError> {
    let fits = |name: &str| !name.is_empty() && name.len() <= NAME_BYTES_MAX;
    let account = i64::try_from(source.account).ok();
    let (Some(account), true) = (account, fits(source.project) && fits(source.run)) else {
        return Err(refused("usage_source_invalid"));
    };
    db.execute_batch("SAVEPOINT usage_record").map_err(failed)?;
    let written = write(db, now_ms, account, source, shape, output);
    let end = match written {
        Ok(()) => "RELEASE usage_record",
        Err(_) => "ROLLBACK TO usage_record; RELEASE usage_record",
    };
    db.execute_batch(end).map_err(failed)?;
    written
}

fn refused(code: &str) -> StorageError {
    StorageError(code.to_owned())
}

fn failed(_: rusqlite::Error) -> StorageError {
    refused("usage_record_failed")
}

fn write(
    db: &Connection,
    now_ms: u64,
    account: i64,
    source: &RunSource<'_>,
    shape: Shape,
    output: &[u8],
) -> Result<(), StorageError> {
    let known = db
        .query_row(
            "SELECT 1 FROM model_accounts WHERE seq=?1",
            [account],
            |_| Ok(()),
        )
        .optional()
        .map_err(failed)?;
    known.ok_or_else(|| refused("usage_account_unknown"))?;
    let whole = output
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(&output[..0], |end| &output[..end]);
    let mut codex = Codex {
        model: source.model.and_then(model_name).unwrap_or_default(),
        usage_records: false,
    };
    let mut elsewhere = false;
    for line in whole.split(|byte| *byte == b'\n') {
        if line.len() > LINE_BYTES_MAX {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let (reports, readings) = match shape {
            Shape::Output => read(&value, source.run, now_ms, &mut codex),
            Shape::Transcript => (claude_message(&value), Vec::new()),
        };
        for report in reports {
            elsewhere = count(db, now_ms, account, source.project, &report)?;
        }
        for reading in readings.into_iter().filter(|_| !elsewhere) {
            observe(db, account, &reading)?;
        }
    }
    Ok(())
}

/// Adds what a report grew by to the hour of now. Inputs: the writer, the time, the
/// account, the project and the report. Output: whether only other accounts have counted
/// this report, so that what was read beside it is theirs.
fn count(
    db: &Connection,
    now_ms: u64,
    account: i64,
    project: &str,
    report: &Report,
) -> Result<bool, StorageError> {
    let (held, elsewhere): (Counts, bool) = db
        .query_row(
            "SELECT max(input), max(output), max(cache_read), max(cache_write), max(cost_nanos),
                    count(*) > 0 AND max(account=?3) = 0
             FROM model_usage_seen WHERE session=?1 AND item=?2",
            params![report.session, report.item, account],
            |row| {
                let mut held = [0; 5];
                for (at, count) in held.iter_mut().enumerate() {
                    *count = super::unsigned(row.get::<_, Option<i64>>(at)?.unwrap_or(0));
                }
                let others = row.get::<_, Option<bool>>(5)?;
                Ok((held, others.unwrap_or(false)))
            },
        )
        .map_err(failed)?;
    let grown: Counts = std::array::from_fn(|at| report.counts[at].saturating_sub(held[at]));
    if grown == Counts::default() {
        return Ok(elsewhere);
    }
    let kept: Counts = std::array::from_fn(|at| report.counts[at].max(held[at]));
    let [input, output, read, wrote, cost] = kept.map(|count| count as i64);
    db.execute(
        "INSERT OR REPLACE INTO model_usage_seen VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            account,
            report.session,
            report.item,
            input,
            output,
            read,
            wrote,
            cost
        ],
    )
    .map_err(failed)?;
    let hour = (now_ms - now_ms % HOUR_MS) as i64;
    let [input, output, read, wrote, cost] = grown.map(|count| count as i64);
    db.execute(
        "INSERT INTO model_usage VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
         ON CONFLICT(account, hour_ms, project, model) DO UPDATE SET
            input=input+excluded.input, output=output+excluded.output,
            cache_read=cache_read+excluded.cache_read,
            cache_write=cache_write+excluded.cache_write,
            cost_nanos=cost_nanos+excluded.cost_nanos",
        params![
            account,
            hour,
            project,
            report.model,
            input,
            output,
            read,
            wrote,
            cost
        ],
    )
    .map_err(failed)?;
    Ok(false)
}

/// Stores a window reading. A reading of an earlier window than the stored one is left out,
/// and within one window the used share never goes down. Inputs: the writer, the account
/// and the reading.
pub(crate) fn observe(
    db: &Connection,
    account: i64,
    reading: &Reading,
) -> Result<(), StorageError> {
    let sql = match reading.span {
        Span::FiveHour => {
            "UPDATE model_accounts SET
                five_used=CASE WHEN five_resets IS ?3 THEN
                    COALESCE(MAX(five_used, ?2), five_used, ?2) ELSE ?2 END,
                five_resets=?3
             WHERE seq=?1 AND (five_resets IS NULL OR ?3 >= five_resets)"
        }
        Span::Week => {
            "UPDATE model_accounts SET
                week_used=CASE WHEN week_resets IS ?3 THEN
                    COALESCE(MAX(week_used, ?2), week_used, ?2) ELSE ?2 END,
                week_resets=?3
             WHERE seq=?1 AND (week_resets IS NULL OR ?3 >= week_resets)"
        }
    };
    let resets = reading.resets_at_ms.map(|at| at as i64);
    db.execute(sql, params![account, reading.used_percent, resets])
        .map_err(failed)?;
    Ok(())
}

fn read(value: &Value, run: &str, now_ms: u64, codex: &mut Codex) -> (Vec<Report>, Vec<Reading>) {
    match value["type"].as_str() {
        Some("result") => (claude_totals(value, run), Vec::new()),
        Some("rate_limit_event") => (
            Vec::new(),
            claude_window(&value["rate_limit_info"], now_ms)
                .into_iter()
                .collect(),
        ),
        _ => codex_line(value, run, now_ms, codex),
    }
}

/// The session every transcript message is counted under, so history that appears again in
/// another file or session is not counted again.
const TRANSCRIPTS: &str = "claude-messages";
/// The most advisor calls one message is counted for.
const ADVISORS_MAX: usize = 8;

/// The usage of the message an `assistant` transcript line is part of, and of the advisor
/// calls it made, which its own usage leaves out. A message without an id or with a model
/// name that is not one is left out. Input: the line.
fn claude_message(value: &Value) -> Vec<Report> {
    let message = &value["message"];
    let usage = &message["usage"];
    let (Some("assistant"), Some(id)) = (value["type"].as_str(), bounded(&message["id"])) else {
        return Vec::new();
    };
    if !usage.is_object() {
        return Vec::new();
    }
    let own = message["model"].as_str().and_then(model_name);
    let report = |item: String, model: String, usage: &Value| Report {
        session: TRANSCRIPTS.to_owned(),
        counts: claude_counts(&model, usage),
        item,
        model,
    };
    let advisors = usage["iterations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|call| call["type"] == "advisor_message")
        .take(ADVISORS_MAX)
        .enumerate()
        .filter_map(|(at, call)| {
            let model = match call["model"].as_str() {
                Some(named) => model_name(named),
                None => own.clone(),
            }?;
            Some(report(format!("message:{id}:advisor:{at}"), model, call))
        });
    own.clone()
        .map(|model| report(format!("message:{id}"), model, usage))
        .into_iter()
        .chain(advisors)
        .collect()
}

/// A Claude usage object in the store's terms: its input leaves the cached and written
/// parts out already.
fn claude_counts(model: &str, usage: &Value) -> Counts {
    let count = |value: &Value| value.as_u64().unwrap_or(0).min(TOKENS_MAX);
    let split = &usage["cache_creation"];
    let one_hour = count(&split["ephemeral_1h_input_tokens"]);
    let written = count(&usage["cache_creation_input_tokens"])
        .max(count(&split["ephemeral_5m_input_tokens"]) + one_hour);
    let tokens = [
        count(&usage["input_tokens"]),
        count(&usage["output_tokens"]),
        count(&usage["cache_read_input_tokens"]),
        written.min(TOKENS_MAX),
    ];
    let [input, output, read, wrote] = tokens;
    let prompt = input + read + wrote;
    let cost = prices::cost_nanos(model, prompt, tokens)
        .saturating_add(prices::one_hour_nanos(model, prompt, one_hour.min(wrote)))
        .min(COST_NANOS_MAX);
    [input, output, read, wrote, cost]
}

/// The running totals per model a Claude Code `result` line carries. Its `modelUsage`
/// counts the whole session, sub-agents included. Inputs: the line and the run.
fn claude_totals(value: &Value, run: &str) -> Vec<Report> {
    let session = bounded(&value["session_id"]).unwrap_or(run);
    let Some(models) = value["modelUsage"].as_object() else {
        return Vec::new();
    };
    models
        .iter()
        .take(MODELS_MAX)
        .filter_map(|(name, used)| {
            let model = model_name(name)?;
            let count = |key: &str| used[key].as_u64().unwrap_or(0).min(TOKENS_MAX);
            let cost = used["costUSD"]
                .as_f64()
                .filter(|usd| usd.is_finite() && *usd > 0.0)
                .map_or(0, |usd| (usd * 1e9) as u64)
                .min(COST_NANOS_MAX);
            Some(Report {
                session: session.to_owned(),
                item: format!("total:{model}"),
                model,
                counts: [
                    count("inputTokens"),
                    count("outputTokens"),
                    count("cacheReadInputTokens"),
                    count("cacheCreationInputTokens"),
                    cost,
                ],
            })
        })
        .collect()
}

/// The window a Claude Code `rate_limit_event` shows. `utilization` is the used fraction;
/// a rejected window with none is full. Inputs: its `rate_limit_info` and the time.
fn claude_window(info: &Value, now_ms: u64) -> Option<Reading> {
    let (span, length) = match info["rateLimitType"].as_str()? {
        "five_hour" => (Span::FiveHour, FIVE_HOUR_MS),
        "seven_day" => (Span::Week, WEEK_MS),
        _ => return None,
    };
    let used_percent = info["utilization"]
        .as_f64()
        .filter(|used| used.is_finite())
        .map(|used| (used * 100.0).clamp(0.0, 100.0))
        .or_else(|| (info["status"] == "rejected").then_some(100.0));
    let resets_at_ms = info["resetsAt"]
        .as_u64()
        .and_then(|at| at.checked_mul(1000))
        .filter(|at| (1..=now_ms.saturating_add(length)).contains(at));
    (used_percent.is_some() || resets_at_ms.is_some()).then_some(Reading {
        span,
        used_percent,
        resets_at_ms,
    })
}

/// What one Codex rollout line shows. A `token_usage_record` counts by its response, and
/// until one is seen a `token_count` counts its last call by the running totals.
fn codex_line(
    value: &Value,
    run: &str,
    now_ms: u64,
    codex: &mut Codex,
) -> (Vec<Report>, Vec<Reading>) {
    let payload = &value["payload"];
    let none = (Vec::new(), Vec::new());
    let named = payload["model"].as_str().and_then(model_name);
    let report = |item: String, usage: &Value, codex: &Codex| {
        usage.is_object().then(|| Report {
            session: run.to_owned(),
            item,
            model: codex.model.clone(),
            counts: codex_counts(&codex.model, usage),
        })
    };
    match (value["type"].as_str(), payload["type"].as_str()) {
        (Some("session_meta" | "turn_context"), _) => {
            codex.model = named.unwrap_or_else(|| std::mem::take(&mut codex.model));
            none
        }
        (Some("token_usage_record"), _) => {
            codex.usage_records = true;
            let found = bounded(&payload["response_id"])
                .and_then(|id| report(format!("response:{id}"), &payload["usage"], codex));
            (found.into_iter().collect(), Vec::new())
        }
        (Some("event_msg"), Some("token_count")) => {
            let totals = &payload["info"]["total_token_usage"];
            let found = totals["total_tokens"]
                .as_u64()
                .filter(|_| !codex.usage_records)
                .and_then(|sum| {
                    let input = totals["input_tokens"].as_u64().unwrap_or(0);
                    let output = totals["output_tokens"].as_u64().unwrap_or(0);
                    let item = format!("sum:{sum}:{input}:{output}");
                    report(item, &payload["info"]["last_token_usage"], codex)
                });
            let limits = &payload["rate_limits"];
            let windows = ["primary", "secondary"]
                .iter()
                .filter_map(|key| codex_window(&limits[*key], now_ms))
                .collect();
            (found.into_iter().collect(), windows)
        }
        _ => none,
    }
}

/// A Codex usage object in the store's terms: its input counts the cached and written
/// parts, which are taken out here.
fn codex_counts(model: &str, usage: &Value) -> Counts {
    let count = |key: &str| usage[key].as_u64().unwrap_or(0).min(TOKENS_MAX);
    let cached = count("cached_input_tokens");
    let uncached = count("input_tokens").saturating_sub(cached);
    let written = count("cache_write_input_tokens").min(uncached);
    let tokens = [uncached - written, count("output_tokens"), cached, written];
    let cost = prices::cost_nanos(model, count("input_tokens"), tokens).min(COST_NANOS_MAX);
    let [fresh, output, read, wrote] = tokens;
    [fresh, output, read, wrote, cost]
}

fn codex_window(value: &Value, now_ms: u64) -> Option<Reading> {
    let used = value["used_percent"]
        .as_f64()
        .filter(|used| used.is_finite())?;
    let (span, length) = match value["window_minutes"].as_u64()? {
        300 => (Span::FiveHour, FIVE_HOUR_MS),
        10_080 => (Span::Week, WEEK_MS),
        _ => return None,
    };
    let resets_at_ms = match value["resets_at"].as_u64() {
        Some(at) => at.checked_mul(1000),
        None => value["resets_in_seconds"]
            .as_u64()
            .and_then(|within| within.checked_mul(1000))
            .and_then(|within| now_ms.checked_add(within)),
    }
    .filter(|at| (1..=now_ms.saturating_add(length)).contains(at))?;
    Some(Reading {
        span,
        used_percent: Some(used.clamp(0.0, 100.0)),
        resets_at_ms: Some(resets_at_ms),
    })
}

fn bounded(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|name| !name.is_empty() && name.len() <= NAME_BYTES_MAX)
}

/// A model name safe to store and show: printable ASCII within the bound.
fn model_name(name: &str) -> Option<String> {
    let fits = (1..=MODEL_BYTES_MAX).contains(&name.len());
    let shown = fits && name.bytes().all(|byte| byte.is_ascii_graphic());
    shown.then(|| name.into())
}

#[cfg(test)]
mod name_tests;
