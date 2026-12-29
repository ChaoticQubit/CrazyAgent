use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The Codex setting that turns off its feature retrying a refused connect without end, so
/// its own retry counts bound the run.
pub const CODEX_UNBOUNDED_OFF: &str = "features.unbounded_connection_retries=false";

/// The Claude Code variable that caps how many times it retries a model request.
pub const CLAUDE_MAX_RETRIES: &str = "CLAUDE_CODE_MAX_RETRIES";

/// The line every option shows for a listed harness: the engine has no retry switch for
/// it, so each option leaves its own retries.
pub const LISTED_OWN_RETRIES: &str =
    "This harness: its own retries. CrazyAgent sets no retry count for it.";

/// What a harness does when its model provider fails: no retries, its own retries with no
/// endless wait, or its own behaviour untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    StopAtOnce,
    RetryBriefly,
    HarnessDefault,
}

/// Every option, in the order the setting lists them.
pub const ALL: [Retry; 3] = [
    Retry::StopAtOnce,
    Retry::RetryBriefly,
    Retry::HarnessDefault,
];

/// The Codex provider table a run uses: a custom one, named by its id, or Codex's built-in
/// `openai`, which refuses any setting under `model_providers.openai`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexProvider<'a> {
    Custom(&'a str),
    BuiltIn,
}

/// The harness a retry line is for: the three the engine drives, or any listed one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harness {
    ClaudeCode,
    Codex,
    Rcli,
    Listed,
}

/// The `-c` settings a Codex run takes for an option. Inputs: the option and the provider
/// table the run uses. Output: the settings, in order; none under Harness default.
#[inline]
pub fn codex_settings(retry: Retry, provider: CodexProvider<'_>) -> Vec<String> {
    let bounded = (retry != Retry::HarnessDefault).then(|| String::from(CODEX_UNBOUNDED_OFF));
    let own = match (retry, provider) {
        (Retry::StopAtOnce, CodexProvider::Custom(id)) => Some(id),
        _ => None,
    };
    let stops = own.into_iter().flat_map(|id| {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
        assert!(
            !id.is_empty() && id != "openai" && id.bytes().all(plain),
            "a custom Codex provider id is a plain name, never the built-in openai"
        );
        ["request_max_retries", "stream_max_retries"]
            .map(|limit| format!("model_providers.{id}.{limit}=0"))
    });
    let settings: Vec<String> = bounded.into_iter().chain(stops).collect();
    assert!(settings.len() <= 3);
    settings
}

/// The variable a Claude Code run takes for an option. Input: the option. Output: its name
/// and value, or none, which leaves Claude Code's own retries.
#[inline]
pub fn claude_env(retry: Retry) -> Option<(&'static str, &'static str)> {
    (retry == Retry::StopAtOnce).then_some((CLAUDE_MAX_RETRIES, "0"))
}

/// The line the setting shows for an option and a harness. Inputs: the option and the
/// harness. Output: the line.
#[inline]
pub fn harness_line(retry: Retry, harness: Harness) -> &'static str {
    match (retry, harness) {
        (Retry::StopAtOnce, Harness::ClaudeCode) => "Claude Code: no retries.",
        (Retry::StopAtOnce, Harness::Codex) => {
            "Codex: no retries on an API key or address account. With a ChatGPT sign-in Codex takes no retry count, so it only stops waiting for the network without end."
        }
        (_, Harness::Rcli) => "RCLI: one try. The engine never repeats an RCLI request.",
        (Retry::RetryBriefly | Retry::HarnessDefault, Harness::ClaudeCode) => {
            "Claude Code: its own retries, up to 10 with longer waits each time."
        }
        (Retry::RetryBriefly, Harness::Codex) => {
            "Codex: its own retries, without waiting for the network without end."
        }
        (Retry::HarnessDefault, Harness::Codex) => {
            "Codex: its own retries. A provider that refuses connections keeps it waiting for the network without end."
        }
        (_, Harness::Listed) => LISTED_OWN_RETRIES,
    }
}

#[cfg(test)]
mod bounds_tests {
    use super::{CODEX_UNBOUNDED_OFF, CodexProvider, Retry, codex_settings};

    #[test]
    fn codex_takes_no_setting_one_or_three() {
        let own = CodexProvider::Custom("mine_1");
        assert!(codex_settings(Retry::HarnessDefault, own).is_empty());
        assert_eq!(
            codex_settings(Retry::RetryBriefly, own),
            [CODEX_UNBOUNDED_OFF]
        );
        assert_eq!(
            codex_settings(Retry::StopAtOnce, CodexProvider::BuiltIn),
            [CODEX_UNBOUNDED_OFF]
        );
        assert_eq!(
            codex_settings(Retry::StopAtOnce, own),
            [
                CODEX_UNBOUNDED_OFF,
                "model_providers.mine_1.request_max_retries=0",
                "model_providers.mine_1.stream_max_retries=0",
            ]
        );
    }
}
