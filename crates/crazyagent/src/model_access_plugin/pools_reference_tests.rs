#[path = "pools_tests.rs"]
mod pools_tests;
use crate::config::{ModelAccess, ModelAuthentication, ModelConnection, ModelEndpoint};
use crate::pools::{MemberKind, MemberStatus, PoolMember, PoolSummary};

impl MemberKind {
    pub fn reference_of(connection: &ModelConnection) -> Self {
        match (&connection.auth, &connection.endpoint) {
            (ModelAuthentication::NativeManaged { .. }, _) => match connection.harness.as_str() {
                "codex" => Self::Chatgpt,
                "claude" | "claude-code" => Self::Claude,
                _ => Self::Other,
            },
            (ModelAuthentication::ApiKey { .. }, _) => Self::ApiKey,
            (ModelAuthentication::None {}, ModelEndpoint::Http { url }) => {
                let local = url::Url::parse(url).is_ok_and(|url| {
                    matches!(
                        url.host_str(),
                        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
                    )
                });
                if local { Self::Local } else { Self::Url }
            }
            _ => Self::Other,
        }
    }

    pub fn reference_label(self) -> &'static str {
        match self {
            Self::Chatgpt => "ChatGPT",
            Self::Claude => "Claude",
            Self::ApiKey => "API key",
            Self::Url => "URL",
            Self::Local => "Local model",
            Self::Other => "Other",
        }
    }

    fn reference_counted(self, count: usize) -> &'static str {
        match (self, count) {
            (Self::ApiKey, 2..) => "API keys",
            (Self::Url, 2..) => "URLs",
            (Self::Local, 2..) => "Local models",
            _ => self.reference_label(),
        }
    }

    fn reference_subscription(self) -> bool {
        matches!(self, Self::Chatgpt | Self::Claude)
    }
}
impl MemberStatus {
    pub fn reference_label(self) -> &'static str {
        match self {
            Self::SignedIn => "Signed in",
            Self::NotSignedIn => "Not signed in",
            Self::SetUp => "Set up",
        }
    }
}
pub fn reference_summarize(
    catalog: &ModelAccess,
    signed_in: impl Fn(&ModelConnection) -> bool,
) -> Vec<PoolSummary> {
    let summaries: Vec<PoolSummary> = catalog
        .pools
        .iter()
        .map(|pool| {
            let members: Vec<PoolMember> = pool
                .members
                .iter()
                .filter_map(|id| catalog.connections.iter().find(|c| &c.id == id))
                .map(|connection| {
                    let kind = MemberKind::reference_of(connection);
                    let status = if !kind.reference_subscription() {
                        MemberStatus::SetUp
                    } else if signed_in(connection) {
                        MemberStatus::SignedIn
                    } else {
                        MemberStatus::NotSignedIn
                    };
                    PoolMember {
                        id: connection.id.clone(),
                        kind,
                        provider: kind.reference_label().into(),
                        status,
                        status_label: status.reference_label().into(),
                    }
                })
                .collect();
            let mut kinds: Vec<MemberKind> = members.iter().map(|m| m.kind).collect();
            kinds.sort();
            let mut parts: Vec<String> = Vec::new();
            for kind in kinds.iter().copied() {
                let count = kinds.iter().filter(|k| **k == kind).count();
                let part = format!("{count} {}", kind.reference_counted(count));
                if !parts.contains(&part) {
                    parts.push(part);
                }
            }
            PoolSummary {
                id: pool.id.clone(),
                name: pool.name.clone().unwrap_or_else(|| pool.id.as_str().into()),
                summary: if parts.is_empty() {
                    "No accounts".into()
                } else {
                    parts.join(", ")
                },
                members,
                project_count: pool.projects.len(),
                provider_quota_policy: pool.provider_quota_policy,
            }
        })
        .collect();
    assert_eq!(summaries.len(), catalog.pools.len());
    summaries
}
