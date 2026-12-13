#[path = "retry_tests.rs"]
mod retry_tests;
use crate::coord::settings::HarnessKind;
use crate::provider_retry::{CodexProvider, ProviderRetry};

pub const CODEX_UNBOUNDED_OFF: &str = "features.unbounded_connection_retries=false";
pub const CLAUDE_MAX_RETRIES: &str = "CLAUDE_CODE_MAX_RETRIES";
pub const LISTED_OWN_RETRIES: &str =
    "This harness: its own retries. CrazyAgent sets no retry count for it.";
impl ProviderRetry {
    pub fn reference_codex_settings(self, provider: CodexProvider<'_>) -> Vec<String> {
        let mut settings = Vec::new();
        if self == Self::HarnessDefault {
            return settings;
        }
        settings.push(CODEX_UNBOUNDED_OFF.to_owned());
        if let (Self::StopAtOnce, CodexProvider::Custom(id)) = (self, provider) {
            assert!(
                id != "openai"
                    && !id.is_empty()
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'),
                "a custom Codex provider id is a plain name, never the built-in openai"
            );
            settings.push(format!("model_providers.{id}.request_max_retries=0"));
            settings.push(format!("model_providers.{id}.stream_max_retries=0"));
        }
        assert!(settings.len() <= 3);
        settings
    }

    pub fn reference_claude_env(self) -> Option<(&'static str, &'static str)> {
        (self == Self::StopAtOnce).then_some((CLAUDE_MAX_RETRIES, "0"))
    }

    pub fn reference_harness_line(self, harness: HarnessKind) -> &'static str {
        match (self, harness) {
            (Self::StopAtOnce, HarnessKind::ClaudeCode) => "Claude Code: no retries.",
            (Self::StopAtOnce, HarnessKind::Codex) => {
                "Codex: no retries on an API key or address account. With a ChatGPT sign-in Codex takes no retry count, so it only stops waiting for the network without end."
            }
            (_, HarnessKind::Rcli) => "RCLI: one try. The engine never repeats an RCLI request.",
            (Self::RetryBriefly | Self::HarnessDefault, HarnessKind::ClaudeCode) => {
                "Claude Code: its own retries, up to 10 with longer waits each time."
            }
            (Self::RetryBriefly, HarnessKind::Codex) => {
                "Codex: its own retries, without waiting for the network without end."
            }
            (Self::HarnessDefault, HarnessKind::Codex) => {
                "Codex: its own retries. A provider that refuses connections keeps it waiting for the network without end."
            }
            (_, HarnessKind::Listed(_)) => LISTED_OWN_RETRIES,
        }
    }
}
