use crate::config::{ModelAccess, ModelAuthentication, ModelConnection, ModelEndpoint};
use crate::pools::{MemberKind, MemberStatus, PoolMember, PoolSummary};
use crazyagent_plugin_model_access::pools as plugin;

/// The engine's member kind for a plugin kind. Input: the kind. Output: its mirror.
fn kind(kind: plugin::MemberKind) -> MemberKind {
    match kind {
        plugin::MemberKind::Chatgpt => MemberKind::Chatgpt,
        plugin::MemberKind::Claude => MemberKind::Claude,
        plugin::MemberKind::ApiKey => MemberKind::ApiKey,
        plugin::MemberKind::Url => MemberKind::Url,
        plugin::MemberKind::Local => MemberKind::Local,
        plugin::MemberKind::Other => MemberKind::Other,
    }
}

/// The plugin's member kind for an engine kind. Input: the kind. Output: its mirror.
fn plugin_kind(kind: MemberKind) -> plugin::MemberKind {
    match kind {
        MemberKind::Chatgpt => plugin::MemberKind::Chatgpt,
        MemberKind::Claude => plugin::MemberKind::Claude,
        MemberKind::ApiKey => plugin::MemberKind::ApiKey,
        MemberKind::Url => plugin::MemberKind::Url,
        MemberKind::Local => plugin::MemberKind::Local,
        MemberKind::Other => plugin::MemberKind::Other,
    }
}

/// The engine's member status for a plugin status. Input: the status. Output: its mirror.
fn status(status: plugin::MemberStatus) -> MemberStatus {
    match status {
        plugin::MemberStatus::SignedIn => MemberStatus::SignedIn,
        plugin::MemberStatus::NotSignedIn => MemberStatus::NotSignedIn,
        plugin::MemberStatus::SetUp => MemberStatus::SetUp,
    }
}

/// The plugin's member status for an engine status. Input: the status. Output: its mirror.
fn plugin_status(status: MemberStatus) -> plugin::MemberStatus {
    match status {
        MemberStatus::SignedIn => plugin::MemberStatus::SignedIn,
        MemberStatus::NotSignedIn => plugin::MemberStatus::NotSignedIn,
        MemberStatus::SetUp => plugin::MemberStatus::SetUp,
    }
}

/// The parsed URL of a keyless HTTP connection, the only kind whose host the plugin reads,
/// so no other connection pays for a parse. Input: the connection. Output: the URL, or none
/// when there is none to read or it does not parse.
fn parsed(connection: &ModelConnection) -> Option<url::Url> {
    match (&connection.auth, &connection.endpoint) {
        (ModelAuthentication::None {}, ModelEndpoint::Http { url }) => url::Url::parse(url).ok(),
        _ => None,
    }
}

/// One connection as the plugin reads it. Inputs: the connection and its parsed URL from
/// `parsed`. Output: the plugin connection, borrowing both.
fn connection<'a>(
    connection: &'a ModelConnection,
    url: Option<&'a url::Url>,
) -> plugin::Connection<'a> {
    plugin::Connection {
        id: connection.id.as_str(),
        harness: connection.harness.as_str(),
        auth: match &connection.auth {
            ModelAuthentication::NativeManaged { .. } => plugin::Auth::NativeManaged,
            ModelAuthentication::ApiKey { .. } => plugin::Auth::ApiKey,
            ModelAuthentication::None {} => plugin::Auth::NoKey,
            ModelAuthentication::Oauth { .. } => plugin::Auth::Other,
        },
        endpoint: match &connection.endpoint {
            ModelEndpoint::Http { .. } => plugin::Endpoint::Http {
                host: url.and_then(url::Url::host_str),
            },
            ModelEndpoint::Native {} => plugin::Endpoint::Other,
        },
    }
}

/// The kind of account a connection is, through the plugin. Input: the connection.
/// Output: the kind.
pub(crate) fn member_kind(model: &ModelConnection) -> MemberKind {
    let url = parsed(model);
    kind(plugin::member_kind(&connection(model, url.as_ref())))
}

/// The owner's word for a member kind, through the plugin. Input: the kind. Output: the word.
pub(crate) fn kind_label(member: MemberKind) -> &'static str {
    plugin::kind_label(plugin_kind(member))
}

/// The owner's word for a member status, through the plugin. Input: the status. Output:
/// the word.
pub(crate) fn status_label(member: MemberStatus) -> &'static str {
    plugin::status_label(plugin_status(member))
}

/// The pool list through the plugin, each pool converted once and each listed connection
/// converted and its URL parsed once, unlisted ones never, with each pool's id, project
/// count and quota policy taken from the catalog. Inputs: the catalog and the sign-in
/// check. Output: one summary per pool, in catalog order.
pub(crate) fn summarize(
    catalog: &ModelAccess,
    signed_in: impl Fn(&ModelConnection) -> bool,
) -> Vec<PoolSummary> {
    let mut picked: Vec<usize> = Vec::new();
    for id in catalog.pools.iter().flat_map(|pool| &pool.members) {
        if let Some(at) = catalog.connections.iter().position(|c| &c.id == id)
            && !picked.contains(&at)
        {
            picked.push(at);
        }
    }
    assert!(picked.len() <= catalog.connections.len());
    let urls: Vec<Option<url::Url>> = picked
        .iter()
        .map(|at| parsed(&catalog.connections[*at]))
        .collect();
    let views: Vec<plugin::Connection<'_>> = picked
        .iter()
        .zip(&urls)
        .map(|(at, url)| connection(&catalog.connections[*at], url.as_ref()))
        .collect();
    assert_eq!(views.len(), picked.len());
    let members: Vec<Vec<&str>> = catalog
        .pools
        .iter()
        .map(|pool| pool.members.iter().map(|id| id.as_str()).collect())
        .collect();
    let pools: Vec<plugin::Pool<'_>> = catalog
        .pools
        .iter()
        .zip(&members)
        .map(|(pool, members)| plugin::Pool {
            id: pool.id.as_str(),
            name: pool.name.as_deref(),
            members,
        })
        .collect();
    let summaries: Vec<PoolSummary> = plugin::summarize(&views, &pools, |at| {
        signed_in(&catalog.connections[picked[at]])
    })
    .into_iter()
    .zip(&catalog.pools)
    .map(|(summary, pool)| PoolSummary {
        id: pool.id.clone(),
        name: summary.name,
        summary: summary.summary,
        members: summary
            .members
            .into_iter()
            .map(|member| {
                assert!(member.connection < picked.len());
                let (kind, status) = (kind(member.kind), status(member.status));
                PoolMember {
                    id: catalog.connections[picked[member.connection]].id.clone(),
                    kind,
                    provider: kind.label().into(),
                    status,
                    status_label: status.label().into(),
                }
            })
            .collect(),
        project_count: pool.projects.len(),
        provider_quota_policy: pool.provider_quota_policy,
    })
    .collect();
    assert_eq!(summaries.len(), catalog.pools.len());
    summaries
}
