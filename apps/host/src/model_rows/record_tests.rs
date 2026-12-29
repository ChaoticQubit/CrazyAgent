use super::record::{RunSource, record_output, record_transcript};
use super::{ModelRows, PLUGIN, initialize};
use rusqlite::Connection;
use sdk::generated::model_rows::{Limits, Provide, UsageSums, Window};
use sdk::generated::model_store::{ModelSums, Provide as Store};
use serde_json::{Value, json};

const NOW: u64 = 1_800_000_000_000;
const HOUR: u64 = 3_600_000;

fn db() -> Connection {
    let db = Connection::open_in_memory().expect("memory store");
    initialize(&db).expect("schema");
    db.execute_batch(
        "INSERT INTO model_accounts(provider,method,name,model,keyed,signed_in)
           VALUES ('claude','subscription','Work','native-default',0,1)",
    )
    .expect("an account");
    db
}

const SOURCE: RunSource<'static> = RunSource {
    account: 1,
    project: "demo",
    run: "agent-1",
    model: Some("gpt-5"),
};

fn lines(values: &[Value]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| format!("{value}\n").into_bytes())
        .collect()
}

fn feed(db: &Connection, now: u64, values: &[Value]) {
    record_output(db, now, &SOURCE, &lines(values)).expect("recorded");
}

fn result(models: Value) -> Value {
    json!({"type": "result", "session_id": "s1", "usage": {"input_tokens": 999}, "modelUsage": models})
}

fn opus(input: u64, output: u64, usd: f64) -> Value {
    json!({"inputTokens": input, "outputTokens": output, "cacheReadInputTokens": 5,
           "cacheCreationInputTokens": 7, "costUSD": usd})
}

fn table(db: &Connection, since: u64) -> Vec<(String, u64, u64, u64, u64, u64)> {
    ModelRows::new(db, NOW)
        .usage_table(PLUGIN, since)
        .expect("table")
        .rows
        .into_iter()
        .map(|row: ModelSums| {
            (
                row.model,
                row.input,
                row.output,
                row.cache_read,
                row.cache_write,
                row.cost_nanos,
            )
        })
        .collect()
}

fn total(db: &Connection) -> UsageSums {
    ModelRows::new(db, NOW).usage(PLUGIN, 1, 0).expect("sums")
}

fn limits(db: &Connection) -> Limits {
    ModelRows::new(db, NOW)
        .accounts(PLUGIN, None, 8)
        .expect("page")
        .rows
        .remove(0)
        .limits
        .expect("limits")
}

fn window(percent: f64, resets: u64) -> Option<Window> {
    Some(Window {
        used_percent_bits: percent.to_bits(),
        resets_at_ms: Some(resets),
    })
}

#[test]
fn claude_totals_are_counted_once_and_grow_by_the_difference() {
    let db = db();
    let first =
        result(json!({"claude-opus-4[1m]": opus(10, 20, 0.5), "claude-haiku-4": opus(1, 2, 0.25)}));
    feed(&db, NOW, std::slice::from_ref(&first));
    feed(&db, NOW, &[first.clone(), first]);
    assert_eq!(
        table(&db, 0),
        [
            ("claude-haiku-4".to_owned(), 1, 2, 5, 7, 250_000_000),
            ("claude-opus-4[1m]".to_owned(), 10, 20, 5, 7, 500_000_000),
        ]
    );
    feed(
        &db,
        NOW + HOUR,
        &[result(json!({"claude-opus-4[1m]": opus(15, 26, 0.75)}))],
    );
    let sums = total(&db);
    assert_eq!(
        (sums.input, sums.output, sums.cache_read, sums.cost_nanos),
        (16, 28, 10, 1_000_000_000)
    );
    assert_eq!(
        table(&db, NOW - NOW % HOUR + HOUR),
        [("claude-opus-4[1m]".to_owned(), 5, 6, 0, 0, 250_000_000)]
    );
}

#[test]
fn a_part_line_and_an_assistant_line_count_nothing() {
    let db = db();
    let assistant = json!({"type": "assistant", "session_id": "s1",
        "message": {"id": "m", "model": "x", "usage": {"input_tokens": 9, "output_tokens": 9}}});
    let mut output = lines(&[assistant]);
    output.extend(b"not json\n");
    output.extend(
        result(json!({"m": opus(1, 1, 0.0)}))
            .to_string()
            .into_bytes(),
    );
    record_output(&db, NOW, &SOURCE, &output).expect("recorded");
    assert_eq!(table(&db, 0), []);
    output.push(b'\n');
    record_output(&db, NOW, &SOURCE, &output).expect("recorded");
    assert_eq!(total(&db).input, 1);
}

#[test]
fn hostile_counts_and_names_are_bounded() {
    let db = db();
    let huge = json!({"inputTokens": u64::MAX, "outputTokens": -4, "costUSD": 1e300});
    feed(
        &db,
        NOW,
        &[result(json!({"ok": huge, "bad name": opus(1, 1, 1.0)}))],
    );
    assert_eq!(
        table(&db, 0),
        [(
            "ok".to_owned(),
            1_000_000_000,
            0,
            0,
            0,
            1_000_000_000_000_000
        )]
    );
}

#[test]
fn an_unknown_account_or_an_empty_project_keeps_nothing() {
    let db = db();
    let output = lines(&[result(json!({"m": opus(1, 1, 0.0)}))]);
    let unknown = RunSource {
        account: 9,
        ..SOURCE
    };
    let error = record_output(&db, NOW, &unknown, &output).expect_err("refused");
    assert_eq!(error.0, "usage_account_unknown");
    let nameless = RunSource {
        project: "",
        ..SOURCE
    };
    let error = record_output(&db, NOW, &nameless, &output).expect_err("refused");
    assert_eq!(error.0, "usage_source_invalid");
    assert_eq!(total(&db).input, 0);
}

#[test]
fn a_claude_limit_event_updates_its_window_and_leaves_the_other() {
    let db = db();
    let at = NOW / 1000 + 600;
    let event = |kind: &str, info: Value| {
        let mut merged = json!({"rateLimitType": kind, "resetsAt": at, "status": "allowed"});
        merged
            .as_object_mut()
            .expect("object")
            .extend(info.as_object().expect("object").clone());
        json!({"type": "rate_limit_event", "rate_limit_info": merged})
    };
    feed(
        &db,
        NOW,
        &[event("seven_day", json!({"utilization": 0.25}))],
    );
    feed(&db, NOW, &[event("five_hour", json!({"utilization": 0.5}))]);
    feed(
        &db,
        NOW,
        &[
            event("five_hour", json!({"utilization": 0.4})),
            event("seven_day_opus", json!({"utilization": 1.0})),
        ],
    );
    let held = limits(&db);
    assert_eq!(held.five_hour, window(50.0, at * 1000));
    assert_eq!(held.weekly, window(25.0, at * 1000));
    feed(
        &db,
        NOW,
        &[event("five_hour", json!({"status": "rejected"}))],
    );
    assert_eq!(limits(&db).five_hour, window(100.0, at * 1000));
    feed(
        &db,
        NOW,
        &[event(
            "five_hour",
            json!({"resetsAt": at - 60, "utilization": 0.1}),
        )],
    );
    assert_eq!(limits(&db).five_hour, window(100.0, at * 1000));
    feed(
        &db,
        NOW,
        &[event("five_hour", json!({"resetsAt": at + 60}))],
    );
    let renewed = limits(&db).five_hour;
    assert_eq!(renewed, None);
}

#[test]
fn a_codex_rollout_counts_each_call_once_and_reads_both_windows() {
    let db = db();
    let at = NOW / 1000 + 600;
    let count = |sum: u64| {
        json!({"type": "event_msg", "payload": {"type": "token_count",
            "info": {"total_token_usage": {"total_tokens": sum, "input_tokens": sum, "output_tokens": 0},
                     "last_token_usage": {"input_tokens": 100, "cached_input_tokens": 40,
                                          "output_tokens": 8}},
            "rate_limits": {
                "primary": {"used_percent": 12.5, "window_minutes": 300, "resets_at": at},
                "secondary": {"used_percent": 130.0, "window_minutes": 10080, "resets_in_seconds": 600}}}})
    };
    let rollout = [
        json!({"type": "turn_context", "payload": {"model": "gpt-5-codex"}}),
        count(108),
        count(108),
        count(216),
    ];
    feed(&db, NOW, &rollout);
    feed(&db, NOW, &rollout);
    assert_eq!(
        table(&db, 0),
        [("gpt-5-codex".to_owned(), 120, 16, 80, 0, 320_000)]
    );
    let held = limits(&db);
    assert_eq!(held.five_hour, window(12.5, at * 1000));
    assert_eq!(held.weekly, window(100.0, NOW + 600_000));
}

#[test]
fn a_codex_usage_record_replaces_the_token_counts_after_it() {
    let db = db();
    let usage = json!({"input_tokens": 10, "output_tokens": 2});
    feed(
        &db,
        NOW,
        &[
            json!({"type": "token_usage_record", "payload": {"response_id": "r1", "usage": usage}}),
            json!({"type": "event_msg", "payload": {"type": "token_count",
                "info": {"total_token_usage": {"total_tokens": 12}, "last_token_usage": usage}}}),
        ],
    );
    assert_eq!(table(&db, 0), [("gpt-5".to_owned(), 10, 2, 0, 0, 32_500)]);
}

fn said(id: Value, model: Value, usage: Value) -> Value {
    json!({"type": "assistant", "sessionId": "s1",
           "message": {"id": id, "role": "assistant", "model": model, "usage": usage}})
}

fn transcribed(db: &Connection, values: &[Value]) {
    record_transcript(db, NOW, &SOURCE, &lines(values)).expect("recorded");
}

fn used(input: u64, output: u64) -> Value {
    json!({"input_tokens": input, "output_tokens": output,
           "cache_read_input_tokens": 3, "cache_creation_input_tokens": 4})
}

const OPUS: &str = "claude-opus-5";

#[test]
fn a_transcript_message_counts_once_at_its_largest_usage() {
    let db = db();
    let first = said(json!("m1"), json!(OPUS), used(10, 1));
    let last = said(json!("m1"), json!(OPUS), used(10, 20));
    transcribed(&db, &[first.clone(), last.clone(), first]);
    let mut moved = last;
    moved["sessionId"] = json!("s2");
    transcribed(&db, &[moved]);
    let counted = table(&db, 0);
    assert_eq!(counted.len(), 1);
    let (model, input, output, read, write, cost) = counted[0].clone();
    assert_eq!(
        (model.as_str(), input, output, read, write),
        (OPUS, 10, 20, 3, 4)
    );
    assert!(cost > 0);
}

#[test]
fn one_hour_cache_writes_cost_twice_the_input_rate() {
    let db = db();
    let usage = json!({"cache_creation_input_tokens": 1000,
        "cache_creation": {"ephemeral_1h_input_tokens": 1000}});
    transcribed(&db, &[said(json!("m1"), json!(OPUS), usage)]);
    assert_eq!(table(&db, 0)[0].5, 1000 * 10_000);
}

#[test]
fn advisor_calls_count_under_their_own_model() {
    let db = db();
    let mut usage = used(1, 2);
    usage["iterations"] = json!([
        {"type": "message", "input_tokens": 50},
        {"type": "advisor_message", "model": "claude-sonnet-4-5", "input_tokens": 7, "output_tokens": 8},
    ]);
    transcribed(&db, &[said(json!("m1"), json!(OPUS), usage)]);
    let mut counted: Vec<_> = table(&db, 0)
        .into_iter()
        .map(|row| (row.0, row.1, row.2))
        .collect();
    counted.sort();
    assert_eq!(
        counted,
        [
            (OPUS.to_owned(), 1, 2),
            ("claude-sonnet-4-5".to_owned(), 7, 8)
        ]
    );
}

#[test]
fn what_a_transcript_should_not_hold_counts_nothing() {
    let db = db();
    let totals = result(json!({"claude-opus": opus(1, 1, 0.1)}));
    let codex = json!({"type": "token_usage_record",
        "payload": {"response_id": "r", "usage": {"input_tokens": 5}}});
    let odd = [
        totals,
        codex,
        json!({"type": "user", "message": {"id": "u", "model": OPUS, "usage": used(5, 5)}}),
        said(json!(""), json!(OPUS), used(5, 5)),
        said(json!("x".repeat(200)), json!(OPUS), used(5, 5)),
        said(json!("m1"), json!("made up\u{7}"), used(5, 5)),
        said(json!("m2"), json!(7), used(5, 5)),
        said(
            json!("m3"),
            json!(OPUS),
            json!({"input_tokens": -4, "output_tokens": 1e30,
            "cache_read_input_tokens": "9", "cache_creation_input_tokens": 2.5}),
        ),
    ];
    let mut bytes = lines(&odd);
    bytes.extend_from_slice(b"\xff\xfe not json\n{\"type\":\"assistant\"");
    record_transcript(&db, NOW, &SOURCE, &bytes).expect("recorded");
    assert_eq!(table(&db, 0), []);
}

#[test]
fn an_enormous_count_is_bounded() {
    let db = db();
    let usage = json!({"input_tokens": u64::MAX, "cache_creation":
        {"ephemeral_1h_input_tokens": u64::MAX, "ephemeral_5m_input_tokens": u64::MAX}});
    transcribed(&db, &[said(json!("m1"), json!(OPUS), usage)]);
    let row = table(&db, 0)[0].clone();
    assert_eq!((row.1, row.4), (1_000_000_000, 1_000_000_000));
}

#[test]
fn an_assistant_line_on_the_output_is_not_counted_beside_the_result() {
    let db = db();
    let mut streamed = said(json!("m1"), json!(OPUS), used(10, 1));
    streamed["session_id"] = json!("s1");
    feed(&db, NOW, &[streamed]);
    assert_eq!(table(&db, 0), []);
}

#[test]
fn a_setting_is_the_value_stored_under_its_key_or_none() {
    let db = db();
    let rows = crate::model_rows::ModelRows::new(&db, 1);
    assert_eq!(rows.setting("app_strategy"), Ok(None));
    db.execute_batch("INSERT INTO model_settings(key,value) VALUES('app_strategy','round')")
        .expect("a setting");
    assert_eq!(rows.setting("app_strategy"), Ok(Some("round".to_owned())));
    assert_eq!(rows.setting("app_strateg"), Ok(None));
    db.execute_batch("DROP TABLE model_settings").expect("gone");
    assert!(rows.setting("app_strategy").is_err());
}
