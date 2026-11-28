use super::{CLAUDE_MAX_RETRIES, CODEX_UNBOUNDED_OFF, LISTED_OWN_RETRIES};
use crate::coord::settings::HarnessKind;
use crate::provider_retry::{self, CodexProvider, ProviderRetry};
use crazyagent_plugin_model_access::retry as plugin;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// The reference copies are the base lines with `reference_` added at the start of each
/// copied fn name, line for line. Output: none.
#[test]
fn the_reference_retry_copies_are_byte_equal_to_the_base() {
    let file = include_str!("retry_reference_tests.rs");
    let (_, body) = file
        .split_once("\n\n")
        .expect("the prelude ends at the first blank line");
    let stripped = body.replace("pub fn reference_", "pub fn ");
    let base = include_str!("retry_tests_base.txt");
    assert_eq!(stripped.lines().count(), base.lines().count());
    for (at, (copied, original)) in stripped.lines().zip(base.lines()).enumerate() {
        assert_eq!(copied, original, "line {}", at + 1);
    }
    assert_eq!(body.matches("reference_").count(), 3);
}

/// The plugin's settings, variable and line equal the reference for every option, every
/// provider table and every harness, including listed ones, and a bad custom id panics in
/// both or in neither. Output: none.
#[test]
fn the_plugin_retry_options_equal_the_reference_for_every_choice() {
    let providers = [
        CodexProvider::BuiltIn,
        CodexProvider::Custom("crazyagent"),
        CodexProvider::Custom("crazyagent_endpoint"),
        CodexProvider::Custom("A1_b"),
    ];
    let harnesses = [
        HarnessKind::ClaudeCode,
        HarnessKind::Codex,
        HarnessKind::Rcli,
        HarnessKind::Listed("gemini"),
        HarnessKind::Listed("x"),
    ];
    let mut compared = 0usize;
    for retry in ProviderRetry::ALL {
        for provider in providers {
            assert_eq!(
                retry.codex_settings(provider),
                retry.reference_codex_settings(provider)
            );
            compared += 1;
        }
        assert_eq!(retry.claude_env(), retry.reference_claude_env());
        for harness in harnesses {
            assert_eq!(
                retry.harness_line(harness),
                retry.reference_harness_line(harness)
            );
            compared += 1;
        }
        for bad in ["openai", "", "a-b", "a.b"] {
            let provider = CodexProvider::Custom(bad);
            let ours = catch_unwind(AssertUnwindSafe(|| retry.codex_settings(provider)));
            let theirs = catch_unwind(AssertUnwindSafe(|| {
                retry.reference_codex_settings(provider)
            }));
            assert_eq!(ours.is_err(), theirs.is_err(), "{retry:?} {bad:?}");
            assert_eq!(ours.is_err(), retry == ProviderRetry::StopAtOnce);
            if let (Ok(ours), Ok(theirs)) = (ours, theirs) {
                assert_eq!(ours, theirs);
            }
        }
    }
    assert_eq!(compared, 3 * (4 + 5));
}

/// The engine's retry constants are the plugin's, and both read the 2.4.4 text.
/// Output: none.
#[test]
fn the_engine_retry_constants_are_the_plugin_constants() {
    for (engine, owned, reference) in [
        (
            provider_retry::CODEX_UNBOUNDED_OFF,
            plugin::CODEX_UNBOUNDED_OFF,
            CODEX_UNBOUNDED_OFF,
        ),
        (
            provider_retry::CLAUDE_MAX_RETRIES,
            plugin::CLAUDE_MAX_RETRIES,
            CLAUDE_MAX_RETRIES,
        ),
        (
            provider_retry::LISTED_OWN_RETRIES,
            plugin::LISTED_OWN_RETRIES,
            LISTED_OWN_RETRIES,
        ),
    ] {
        assert_eq!(engine, owned);
        assert_eq!(owned, reference);
        assert_eq!(engine.as_ptr(), owned.as_ptr());
    }
}
