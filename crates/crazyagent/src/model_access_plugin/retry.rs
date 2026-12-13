use crate::coord::settings::HarnessKind;
use crate::provider_retry::{CodexProvider, ProviderRetry};
use crazyagent_plugin_model_access::retry as plugin;

/// The plugin's option for an engine option. Input: the option. Output: its mirror.
fn retry(choice: ProviderRetry) -> plugin::Retry {
    match choice {
        ProviderRetry::StopAtOnce => plugin::Retry::StopAtOnce,
        ProviderRetry::RetryBriefly => plugin::Retry::RetryBriefly,
        ProviderRetry::HarnessDefault => plugin::Retry::HarnessDefault,
    }
}

/// The plugin's provider table for an engine one, borrowing the custom id. Input: the
/// table. Output: its mirror.
fn provider(table: CodexProvider<'_>) -> plugin::CodexProvider<'_> {
    match table {
        CodexProvider::Custom(id) => plugin::CodexProvider::Custom(id),
        CodexProvider::BuiltIn => plugin::CodexProvider::BuiltIn,
    }
}

/// The plugin's harness for an engine harness kind; a listed kind's id is not read.
/// Input: the kind. Output: its mirror.
fn harness(kind: HarnessKind) -> plugin::Harness {
    match kind {
        HarnessKind::ClaudeCode => plugin::Harness::ClaudeCode,
        HarnessKind::Codex => plugin::Harness::Codex,
        HarnessKind::Rcli => plugin::Harness::Rcli,
        HarnessKind::Listed(_) => plugin::Harness::Listed,
    }
}

/// The Codex `-c` settings for an option, through the plugin. Inputs: the option and the
/// provider table. Output: the settings, in order.
#[inline]
pub(crate) fn codex_settings(choice: ProviderRetry, table: CodexProvider<'_>) -> Vec<String> {
    plugin::codex_settings(retry(choice), provider(table))
}

/// The Claude Code variable for an option, through the plugin. Input: the option.
/// Output: its name and value, or none.
#[inline]
pub(crate) fn claude_env(choice: ProviderRetry) -> Option<(&'static str, &'static str)> {
    plugin::claude_env(retry(choice))
}

/// The setting's line for an option and a harness, through the plugin. Inputs: the
/// option and the harness kind. Output: the line.
#[inline]
pub(crate) fn harness_line(choice: ProviderRetry, kind: HarnessKind) -> &'static str {
    plugin::harness_line(retry(choice), harness(kind))
}
