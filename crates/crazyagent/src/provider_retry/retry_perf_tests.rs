use super::*;
use crate::perf_kit::{Row, SAMPLES, time};
use std::hint::black_box;

/// Times the retry launch options: the owner's view of every option and harness, the
/// Codex settings for each option on a custom and the built-in provider table, and the
/// Claude Code variable for each option. The same file runs at the base for the other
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
    time(&row("view.options_3.harnesses_3", 1000), SAMPLES, || {
        black_box(view(black_box(ProviderRetry::RetryBriefly)));
    });
    for (retry, custom, built_in, env) in [
        (
            ProviderRetry::StopAtOnce,
            "codex_settings.stop_at_once.custom",
            "codex_settings.stop_at_once.built_in",
            "claude_env.stop_at_once",
        ),
        (
            ProviderRetry::RetryBriefly,
            "codex_settings.retry_briefly.custom",
            "codex_settings.retry_briefly.built_in",
            "claude_env.retry_briefly",
        ),
        (
            ProviderRetry::HarnessDefault,
            "codex_settings.harness_default.custom",
            "codex_settings.harness_default.built_in",
            "claude_env.harness_default",
        ),
    ] {
        time(&row(custom, 1000), SAMPLES, || {
            black_box(black_box(retry).codex_settings(CodexProvider::Custom("crazyagent")));
        });
        time(&row(built_in, 1000), SAMPLES, || {
            black_box(black_box(retry).codex_settings(CodexProvider::BuiltIn));
        });
        time(&row(env, 10000), SAMPLES, || {
            black_box(black_box(retry).claude_env());
        });
    }
}
