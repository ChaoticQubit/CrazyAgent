use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The kind of account a pool member is, in the order a pool summary lists kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MemberKind {
    Chatgpt,
    Claude,
    ApiKey,
    Url,
    Local,
    Other,
}

/// Whether a pool member can take work: a subscription signed in or not, or set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberStatus {
    SignedIn,
    NotSignedIn,
    SetUp,
}

/// How a connection authenticates: a managed sign-in, an API key, no key, or another way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Auth {
    NativeManaged,
    ApiKey,
    NoKey,
    Other,
}

/// Where a connection sends its requests: an HTTP endpoint with its host when the URL
/// parsed and had one, or another endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endpoint<'a> {
    Http { host: Option<&'a str> },
    Other,
}

/// One model connection as the pool summary reads it: its id, harness, auth and endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connection<'a> {
    pub id: &'a str,
    pub harness: &'a str,
    pub auth: Auth,
    pub endpoint: Endpoint<'a>,
}

/// One account pool as the summary reads it: its id, its name when set and its member ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pool<'a> {
    pub id: &'a str,
    pub name: Option<&'a str>,
    pub members: &'a [&'a str],
}

/// One pool member: its index into the caller's connections, its kind and its status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member {
    pub connection: usize,
    pub kind: MemberKind,
    pub status: MemberStatus,
}

/// One pool's summary line, its shown name and its members in pool order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub summary: String,
    pub name: String,
    pub members: Vec<Member>,
}

/// Names the kind of account a connection is, in owner terms: ChatGPT or Claude for a
/// managed sign-in by harness, API key, local model for a loopback host, URL, or Other.
/// Input: the connection. Output: the kind.
pub fn member_kind(connection: &Connection<'_>) -> MemberKind {
    match (connection.auth, connection.endpoint) {
        (Auth::NativeManaged, _) => match connection.harness {
            "codex" => MemberKind::Chatgpt,
            "claude" | "claude-code" => MemberKind::Claude,
            _ => MemberKind::Other,
        },
        (Auth::ApiKey, _) => MemberKind::ApiKey,
        (Auth::NoKey, Endpoint::Http { host }) => {
            if matches!(host, Some("127.0.0.1" | "localhost" | "[::1]" | "::1")) {
                MemberKind::Local
            } else {
                MemberKind::Url
            }
        }
        _ => MemberKind::Other,
    }
}

/// The owner's word for a member kind. Input: the kind. Output: the word.
pub fn kind_label(kind: MemberKind) -> &'static str {
    match kind {
        MemberKind::Chatgpt => "ChatGPT",
        MemberKind::Claude => "Claude",
        MemberKind::ApiKey => "API key",
        MemberKind::Url => "URL",
        MemberKind::Local => "Local model",
        MemberKind::Other => "Other",
    }
}

/// The owner's word for a member status. Input: the status. Output: the word.
pub fn status_label(status: MemberStatus) -> &'static str {
    match status {
        MemberStatus::SignedIn => "Signed in",
        MemberStatus::NotSignedIn => "Not signed in",
        MemberStatus::SetUp => "Set up",
    }
}

/// The kind's word for a count of members: API keys, URLs and local models counted more
/// than once read in the plural; provider names stay as they are. Inputs: the kind and
/// the count. Output: the word.
fn counted(kind: MemberKind, count: usize) -> &'static str {
    match (kind, count) {
        (MemberKind::ApiKey, 2..) => "API keys",
        (MemberKind::Url, 2..) => "URLs",
        (MemberKind::Local, 2..) => "Local models",
        _ => kind_label(kind),
    }
}

/// The line under a pool's name: how many members of each kind it has, in the order
/// `MemberKind` lists them.
fn tally(members: &[Member]) -> String {
    let mut counts: BTreeMap<MemberKind, usize> = BTreeMap::new();
    for member in members {
        *counts.entry(member.kind).or_default() += 1;
    }
    let parts: Vec<String> = counts
        .into_iter()
        .map(|(kind, count)| format!("{count} {}", counted(kind, count)))
        .collect();
    if parts.is_empty() {
        return "No accounts".into();
    }
    parts.join(", ")
}

/// Builds the plain pool list shown to the owner: per pool, each member found among the
/// connections with its kind and status, and a line such as "2 ChatGPT, 1 API key".
/// Inputs: the connections, the pools and whether connection `i` is signed in, asked only
/// for subscription kinds. Output: one summary per pool, in pool order.
pub fn summarize(
    connections: &[Connection<'_>],
    pools: &[Pool<'_>],
    signed_in: impl Fn(usize) -> bool,
) -> Vec<Summary> {
    let member = |id: &&str| {
        let at = connections.iter().position(|one| one.id == *id)?;
        let kind = member_kind(&connections[at]);
        let status = match kind {
            MemberKind::Chatgpt | MemberKind::Claude if signed_in(at) => MemberStatus::SignedIn,
            MemberKind::Chatgpt | MemberKind::Claude => MemberStatus::NotSignedIn,
            _ => MemberStatus::SetUp,
        };
        Some(Member {
            connection: at,
            kind,
            status,
        })
    };
    let one = |pool: &Pool<'_>| {
        let members: Vec<Member> = pool.members.iter().filter_map(member).collect();
        Summary {
            summary: tally(&members),
            name: pool.name.unwrap_or(pool.id).into(),
            members,
        }
    };
    pools.iter().map(one).collect()
}

#[cfg(test)]
mod tests;
