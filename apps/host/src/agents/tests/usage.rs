use std::time::{Duration, Instant};

use sdk::generated::agents::Provide;
use sdk::generated::model_store::Provide as _;

use super::{Case, PLUGIN};
use crate::model_rows::ModelRows;
use crate::poll_support::poll_until;
use crate::store;

/// A fake Claude Code that reports the session's running totals: 100 input tokens, and on a
/// later launch in the same worktree 130 for the same session.
const CLAUDE: &str = r#"#!/bin/sh
read -r task
n=100; [ -e ran ] && n=130; : > ran
printf '{"type":"result","session_id":"s1","modelUsage":{"claude-opus":{"inputTokens":%s,"outputTokens":10,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"costUSD":0.5}}}\n' $n
while read -r line; do :; done
"#;

/// A fake Codex whose rollout holds one response, and on a later launch in the same
/// worktree that response again and one more.
const CODEX: &str = r#"#!/bin/sh
read -r initialize
dir="$CODEX_HOME/sessions/2026/12/23"
mkdir -p "$dir"
file="$dir/rollout-2026-12-23T00-00-00-thread.jsonl"
record() {
  printf '{"type":"token_usage_record","payload":{"response_id":"%s","usage":{"input_tokens":1000,"cached_input_tokens":0,"output_tokens":100}}}\n' "$1" >> "$file"
}
printf '{"type":"turn_context","payload":{"model":"gpt-5"}}\n' > "$file"
record r1
[ -e ran ] && record r2
: > ran
while read -r line; do :; done
"#;

/// Adds account 7, the one the test case picks.
pub(super) fn account(case: &Case) {
    store::open(&case.state_root())
        .expect("the store")
        .execute_batch(
            "INSERT INTO model_accounts(seq,provider,method,name,model,keyed,signed_in)
               VALUES (7,'claude','subscription','Work','native-default',0,1)",
        )
        .expect("an account");
}

/// Input, output and nanodollars the store counts for account 7.
pub(super) fn counted(case: &Case) -> [u64; 3] {
    let db = store::reader(&case.state_root()).expect("a reader");
    ModelRows::new(&db, u64::MAX / 2)
        .usage_table("model-access", 0)
        .expect("the table")
        .rows
        .iter()
        .fold([0; 3], |sum, row| {
            [
                sum[0] + row.input,
                sum[1] + row.output,
                sum[2] + row.cost_nanos,
            ]
        })
}

pub(super) fn counts(case: &Case, expected: [u64; 2]) -> u64 {
    let mut last = [0; 3];
    let reached = poll_until(Instant::now() + Duration::from_secs(60), || {
        last = counted(case);
        last[..2] == expected
    });
    assert!(reached, "counted {last:?}, not {expected:?}");
    last[2]
}

/// Starts an agent of a harness, restarts the host over the same state and starts the agent
/// again. Inputs: the harness, its fake and the totals after each launch. Output: the cost
/// after each launch.
fn across_a_host_restart(harness: &str, script: &str, totals: [[u64; 2]; 2]) -> [u64; 2] {
    let mut case = Case::new();
    case.fake(
        if harness == "codex" {
            "codex"
        } else {
            "claude"
        },
        script,
    );
    account(&case);
    let agent = case
        .caps
        .start(PLUGIN, "p1".into(), harness.into(), "t".into())
        .expect("started");
    let first = counts(&case, totals[0]);
    let next = case.restarted();
    drop(std::mem::replace(&mut case.caps, next));
    assert_eq!(counted(&case)[..2], totals[0], "stopping counted again");
    case.caps.restart(PLUGIN, agent.id.clone()).expect("again");
    let second = counts(&case, totals[1]);
    case.caps.stop(PLUGIN, agent.id).expect("stopped");
    assert_eq!(counts(&case, totals[1]), second);
    [first, second]
}

#[test]
fn claude_usage_is_counted_once_across_a_host_restart() {
    let cost = across_a_host_restart("claude-code", CLAUDE, [[100, 10], [130, 10]]);
    assert_eq!(cost, [500_000_000, 500_000_000]);
}

#[test]
fn codex_usage_is_counted_once_and_priced_across_a_host_restart() {
    let cost = across_a_host_restart("codex", CODEX, [[1000, 100], [2000, 200]]);
    assert!(cost[0] > 0 && cost[1] == 2 * cost[0], "{cost:?}");
}
