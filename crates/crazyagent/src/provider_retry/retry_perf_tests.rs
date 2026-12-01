use super::*;
use crate::perf_kit::{Row, SAMPLES, time};
use std::hint::black_box;

/// Calls one step 1000 times. A row's figure is then per 1000 calls: whole ns under a
/// 10 us median, else whole us, which is ns per call. Input: the step. Output: none.
fn thousand(mut step: impl FnMut()) {
    for _ in 0..1000 {
        step();
    }
}

/// Times the retry launch options: the owner's view of every option and harness, the
/// Codex settings for each option on a custom and the built-in provider table, and the
/// Claude Code variable for each option, each sample timing 1000 calls of those two,
/// so every option keeps its row. The same file runs at the base for the other
/// side. Prints one PERF line per row and asserts no time.
#[test]
#[ignore = "timing row: run through scripts/perf/run.sh"]
fn retry_p95_by_option() {
    let row = |name, batch| Row {
        layer: 3,
        module: "app",
        name,
        batch,
    };
    assert_eq!(
        view(ProviderRetry::RetryBriefly).notes.len(),
        ProviderRetry::ALL.len() * HarnessKind::ALL.len()
    );
    time(
        &row("provider_retry_view.options_3.harnesses_3", 1000),
        SAMPLES,
        || {
            black_box(view(black_box(ProviderRetry::RetryBriefly)));
        },
    );
    for (retry, custom, built_in, env) in [
        (
            ProviderRetry::StopAtOnce,
            "codex_settings.stop_at_once.custom.calls_1000",
            "codex_settings.stop_at_once.built_in.calls_1000",
            "claude_env.stop_at_once.calls_1000",
        ),
        (
            ProviderRetry::RetryBriefly,
            "codex_settings.retry_briefly.custom.calls_1000",
            "codex_settings.retry_briefly.built_in.calls_1000",
            "claude_env.retry_briefly.calls_1000",
        ),
        (
            ProviderRetry::HarnessDefault,
            "codex_settings.harness_default.custom.calls_1000",
            "codex_settings.harness_default.built_in.calls_1000",
            "claude_env.harness_default.calls_1000",
        ),
    ] {
        time(&row(custom, 10), SAMPLES, || {
            thousand(|| {
                black_box(black_box(retry).codex_settings(CodexProvider::Custom("crazyagent")));
            });
        });
        time(&row(built_in, 10), SAMPLES, || {
            thousand(|| {
                black_box(black_box(retry).codex_settings(CodexProvider::BuiltIn));
            });
        });
        time(&row(env, 10), SAMPLES, || {
            thousand(|| {
                black_box(black_box(retry).claude_env());
            });
        });
    }
}
