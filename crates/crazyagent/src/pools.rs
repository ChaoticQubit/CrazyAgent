use crate::config::{ModelAccess, ModelConnection, ProviderQuotaPolicy};
use crate::protocol::CredentialRef;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberKind {
    Chatgpt,
    Claude,
    ApiKey,
    Url,
    Local,
    Other,
}

impl MemberKind {
    /// Names the kind of account a pool member is, in owner terms.
    /// Input: the member's connection. Output: ChatGPT or Claude for managed
    /// sign-ins, API key, local model for a loopback URL, URL, or Other.
    pub fn of(connection: &ModelConnection) -> Self {
        crate::model_access_plugin::pools::member_kind(connection)
    }

    pub fn label(self) -> &'static str {
        crate::model_access_plugin::pools::kind_label(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberStatus {
    SignedIn,
    NotSignedIn,
    SetUp,
}

impl MemberStatus {
    pub fn label(self) -> &'static str {
        crate::model_access_plugin::pools::status_label(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolMember {
    pub id: CredentialRef,
    pub kind: MemberKind,
    pub provider: String,
    pub status: MemberStatus,
    pub status_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolSummary {
    pub id: CredentialRef,
    pub name: String,
    pub summary: String,
    pub members: Vec<PoolMember>,
    pub project_count: usize,
    #[serde(default)]
    pub provider_quota_policy: ProviderQuotaPolicy,
}

/// Builds the plain pool list shown to the owner.
/// Input: the model-access catalog and a check for whether a managed connection's
/// latest sign-in was observed. Output: one summary per pool, in catalog order,
/// such as "2 ChatGPT, 1 Claude, 1 API key" with each member's status.
pub fn summarize(
    catalog: &ModelAccess,
    signed_in: impl Fn(&ModelConnection) -> bool,
) -> Vec<PoolSummary> {
    crate::model_access_plugin::pools::summarize(catalog, signed_in)
}

#[cfg(all(test, target_os = "macos"))]
mod pools_perf_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const MIXED: &str = r#"accounts = ["codex-1", "codex-2", "claude-1", "api-1", "local-1", "url-1"]
connections = [
  { id = "codex-a", provider = "openai", harness = "codex", protocol = "native", account_ref = "codex-1", endpoint = { kind = "native" }, model = { id = "native-default", author = "openai" }, auth = { method = "native_managed", profile_ref = "codex-profile-a" } },
  { id = "codex-b", provider = "openai", harness = "codex", protocol = "native", account_ref = "codex-2", endpoint = { kind = "native" }, model = { id = "native-default", author = "openai" }, auth = { method = "native_managed", profile_ref = "codex-profile-b" } },
  { id = "claude-a", provider = "anthropic", harness = "claude", protocol = "native", account_ref = "claude-1", endpoint = { kind = "native" }, model = { id = "native-default", author = "anthropic" }, auth = { method = "native_managed", profile_ref = "claude-profile-a" } },
  { id = "api-a", provider = "openrouter", harness = "rcli", protocol = "openai-chat", account_ref = "api-1", endpoint = { kind = "http", url = "https://openrouter.ai/api/v1" }, model = { id = "some/model", author = "openrouter" }, auth = { method = "api_key", credential_ref = "api-key-ref" } },
  { id = "local-a", provider = "openai-compatible", harness = "rcli", protocol = "openai-chat", account_ref = "local-1", endpoint = { kind = "http", url = "http://127.0.0.1:11434/v1" }, model = { id = "qwen2.5:0.5b", author = "openai-compatible" }, auth = { method = "none" } },
  { id = "url-a", provider = "openai-compatible", harness = "rcli", protocol = "openai-chat", account_ref = "url-1", endpoint = { kind = "http", url = "https://models.example.invalid/v1" }, model = { id = "m", author = "openai-compatible" }, auth = { method = "none" } },
]
pools = [
  { id = "pool-mixed", name = "Everything", members = ["claude-a", "api-a", "codex-a", "codex-b", "local-a", "url-a"], projects = ["demo"], roles = ["project_leader"], fallback_allowed = false },
  { id = "pool-plain", members = ["codex-a"], projects = [], roles = [], fallback_allowed = false },
]"#;

    #[test]
    fn a_mixed_pool_reads_as_plain_counts_with_member_status() {
        let catalog: ModelAccess = toml::from_str(MIXED).unwrap();
        catalog.validate().unwrap();
        let summaries = summarize(&catalog, |connection| connection.id.as_str() == "codex-a");
        assert_eq!(summaries.len(), 2);
        let mixed = &summaries[0];
        assert_eq!(mixed.name, "Everything");
        assert_eq!(
            mixed.summary,
            "2 ChatGPT, 1 Claude, 1 API key, 1 URL, 1 Local model"
        );
        assert_eq!(mixed.project_count, 1);
        let status: Vec<(&str, &str, &str)> = mixed
            .members
            .iter()
            .map(|m| (m.id.as_str(), m.provider.as_str(), m.status_label.as_str()))
            .collect();
        assert_eq!(
            status,
            vec![
                ("claude-a", "Claude", "Not signed in"),
                ("api-a", "API key", "Set up"),
                ("codex-a", "ChatGPT", "Signed in"),
                ("codex-b", "ChatGPT", "Not signed in"),
                ("local-a", "Local model", "Set up"),
                ("url-a", "URL", "Set up"),
            ]
        );
        assert_eq!(summaries[1].name, "pool-plain");
        assert_eq!(summaries[1].summary, "1 ChatGPT");
        assert_eq!(summaries[1].project_count, 0);
    }

    const TWO_OF_EACH: &str = r#"accounts = ["codex-1", "codex-2", "claude-1", "api-1", "api-2", "local-1", "local-2", "url-1", "url-2"]
connections = [
  { id = "codex-a", provider = "openai", harness = "codex", protocol = "native", account_ref = "codex-1", endpoint = { kind = "native" }, model = { id = "native-default", author = "openai" }, auth = { method = "native_managed", profile_ref = "codex-profile-a" } },
  { id = "codex-b", provider = "openai", harness = "codex", protocol = "native", account_ref = "codex-2", endpoint = { kind = "native" }, model = { id = "native-default", author = "openai" }, auth = { method = "native_managed", profile_ref = "codex-profile-b" } },
  { id = "claude-a", provider = "anthropic", harness = "claude", protocol = "native", account_ref = "claude-1", endpoint = { kind = "native" }, model = { id = "native-default", author = "anthropic" }, auth = { method = "native_managed", profile_ref = "claude-profile-a" } },
  { id = "api-a", provider = "openrouter", harness = "rcli", protocol = "openai-chat", account_ref = "api-1", endpoint = { kind = "http", url = "https://openrouter.ai/api/v1" }, model = { id = "some/model", author = "openrouter" }, auth = { method = "api_key", credential_ref = "api-key-ref" } },
  { id = "api-b", provider = "openrouter", harness = "rcli", protocol = "openai-chat", account_ref = "api-2", endpoint = { kind = "http", url = "https://openrouter.ai/api/v1" }, model = { id = "other/model", author = "openrouter" }, auth = { method = "api_key", credential_ref = "api-key-ref-2" } },
  { id = "local-a", provider = "openai-compatible", harness = "rcli", protocol = "openai-chat", account_ref = "local-1", endpoint = { kind = "http", url = "http://127.0.0.1:11434/v1" }, model = { id = "qwen2.5:0.5b", author = "openai-compatible" }, auth = { method = "none" } },
  { id = "local-b", provider = "openai-compatible", harness = "rcli", protocol = "openai-chat", account_ref = "local-2", endpoint = { kind = "http", url = "http://127.0.0.1:8080/v1" }, model = { id = "llama", author = "openai-compatible" }, auth = { method = "none" } },
  { id = "url-a", provider = "openai-compatible", harness = "rcli", protocol = "openai-chat", account_ref = "url-1", endpoint = { kind = "http", url = "https://models.example.invalid/v1" }, model = { id = "m", author = "openai-compatible" }, auth = { method = "none" } },
  { id = "url-b", provider = "openai-compatible", harness = "rcli", protocol = "openai-chat", account_ref = "url-2", endpoint = { kind = "http", url = "https://other.example.invalid/v1" }, model = { id = "n", author = "openai-compatible" }, auth = { method = "none" } },
]
pools = [
  { id = "pool-many", name = "Two of each", members = ["codex-a", "codex-b", "claude-a", "api-a", "api-b", "local-a", "local-b", "url-a", "url-b"], projects = [], roles = [], fallback_allowed = false },
]"#;

    /// V243-POOL-SUMMARY-PLURAL: a kind counted more than once reads in the plural, so a pool
    /// says "2 Local models", never "2 Local model"; a provider name stays as it is.
    #[test]
    fn a_pool_summary_names_a_kind_counted_more_than_once_in_the_plural() {
        let catalog: ModelAccess = toml::from_str(TWO_OF_EACH).unwrap();
        catalog.validate().unwrap();
        let summaries = summarize(&catalog, |_| true);
        assert_eq!(
            summaries[0].summary,
            "2 ChatGPT, 1 Claude, 2 API keys, 2 URLs, 2 Local models"
        );
    }
}
