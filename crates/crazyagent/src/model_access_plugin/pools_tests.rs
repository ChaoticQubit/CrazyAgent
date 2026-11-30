use super::reference_summarize;
use crate::config::{
    AccountPool, ModelAccess, ModelAuthentication, ModelConnection, ModelEndpoint, ModelReference,
};
use crate::pools::{MemberKind, MemberStatus};
use crate::protocol::CredentialRef;
use std::cell::RefCell;

/// One engine id. Input: the text. Output: the id.
fn id(text: &str) -> CredentialRef {
    CredentialRef::new(text).unwrap()
}

/// One connection with the harness, auth and endpoint given and fixed other fields.
/// Output: the connection.
fn model(
    name: &str,
    harness: &str,
    auth: ModelAuthentication,
    endpoint: ModelEndpoint,
) -> ModelConnection {
    ModelConnection {
        id: id(name),
        provider: id("provider"),
        harness: id(harness),
        protocol: id("native"),
        account_ref: id(&format!("{name}-account")),
        endpoint,
        model: ModelReference {
            id: "model".into(),
            author: id("author"),
        },
        auth,
    }
}

/// An HTTP endpoint at `url`. Output: the endpoint.
fn http(url: &str) -> ModelEndpoint {
    ModelEndpoint::Http { url: url.into() }
}

/// Every connection shape a pool member can have: managed sign-ins per harness, an API
/// key, OAuth, keyless loopback hosts in each written form, a remote host, an unparseable
/// URL, a URL with no host and a keyless native endpoint. Output: the connections.
fn connections() -> Vec<ModelConnection> {
    let managed = || ModelAuthentication::NativeManaged {
        profile_ref: id("profile"),
    };
    let key = || ModelAuthentication::ApiKey {
        credential_ref: id("key"),
    };
    let none = || ModelAuthentication::None {};
    vec![
        model("codex-a", "codex", managed(), ModelEndpoint::Native {}),
        model("claude-a", "claude", managed(), ModelEndpoint::Native {}),
        model(
            "claude-b",
            "claude-code",
            managed(),
            ModelEndpoint::Native {},
        ),
        model("other-a", "aider", managed(), ModelEndpoint::Native {}),
        model("key-a", "aider", key(), http("https://api.openai.com/v1")),
        model("key-b", "aider", key(), http("http://127.0.0.1:11434/v1")),
        model(
            "oauth-a",
            "aider",
            ModelAuthentication::Oauth {
                credential_ref: id("oauth"),
            },
            http("http://localhost:1"),
        ),
        model(
            "local-a",
            "aider",
            none(),
            http("http://127.0.0.1:11434/v1"),
        ),
        model("local-b", "aider", none(), http("http://LOCALHOST:11434")),
        model("local-c", "aider", none(), http("http://[::1]:1")),
        model(
            "url-a",
            "aider",
            none(),
            http("https://models.example.com/v1"),
        ),
        model("url-b", "aider", none(), http("not a url")),
        model("url-c", "aider", none(), http("data:text/plain,x")),
        model("native-a", "aider", none(), ModelEndpoint::Native {}),
    ]
}

/// A catalog of `count` pools over `connections`: pool `p` takes `p % 9` members in a
/// rotating order, every third pool also names a member with no connection, and every
/// other pool has a name. Output: the catalog.
fn catalog(connections: &[ModelConnection], count: usize) -> ModelAccess {
    let pools = (0..count)
        .map(|at| {
            let mut members: Vec<CredentialRef> = (0..at % 9)
                .map(|step| {
                    connections[(at * 5 + step * 3) % connections.len()]
                        .id
                        .clone()
                })
                .collect();
            if at % 3 == 0 {
                members.push(id("gone-member"));
            }
            AccountPool {
                id: id(&format!("pool-{at}")),
                name: (at % 2 == 0).then(|| format!("Pool {at}")),
                members,
                projects: (0..at % 4).map(|p| id(&format!("project-{p}"))).collect(),
                roles: Vec::new(),
                fallback_allowed: at % 2 == 1,
                provider_quota_policy: Default::default(),
            }
        })
        .collect();
    ModelAccess {
        accounts: connections.iter().map(|c| c.account_ref.clone()).collect(),
        connections: connections.to_vec(),
        pools,
    }
}

/// The reference copies are the base bodies with `reference_` added, line for line.
/// Output: none.
#[test]
fn the_reference_pool_copies_are_byte_equal_to_the_base() {
    let file = include_str!("pools_reference_tests.rs");
    let (_, body) = file
        .split_once("\n\n")
        .expect("the prelude ends at the first blank line");
    let body = body.replace("reference_", "");
    let base = include_str!("pools_tests_base.txt");
    assert_eq!(body.lines().count(), base.lines().count());
    for (at, (copied, original)) in body.lines().zip(base.lines()).enumerate() {
        assert_eq!(copied, original, "line {}", at + 1);
    }
}

/// The plugin pool summaries equal the reference over 0, 1, 15 and 64 pools of every
/// member kind, members signed in and out, a member with no connection and unnamed pools,
/// and the sign-in check is asked the same members in the same order. Output: none.
#[test]
fn the_plugin_pool_summaries_equal_the_reference() {
    let connections = connections();
    for count in [0, 1, 15, 64] {
        let catalog = catalog(&connections, count);
        for parity in [0, 1] {
            let (asked, asked_reference) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
            let check = |seen: &RefCell<Vec<String>>, connection: &ModelConnection| {
                seen.borrow_mut().push(connection.id.as_str().to_owned());
                connection.id.as_str().len() % 2 == parity
            };
            let summaries = crate::pools::summarize(&catalog, |c| check(&asked, c));
            let reference = reference_summarize(&catalog, |c| check(&asked_reference, c));
            assert_eq!(summaries, reference, "{count} pools");
            assert_eq!(asked.into_inner(), asked_reference.into_inner());
        }
    }
}

/// The plugin pool summaries equal the reference when unlisted connections sit ahead of,
/// between and after the listed ones and two pools share a member, and the sign-in check
/// is asked the same members in the same order. Output: none.
#[test]
fn the_plugin_pool_summaries_with_unlisted_connections_equal_the_reference() {
    let connections = connections();
    let mut catalog = catalog(&connections, 2);
    catalog.pools[0].members = vec![id("key-a"), id("local-a"), id("gone-member")];
    catalog.pools[1].members = vec![id("local-a"), id("url-b")];
    for parity in [0, 1] {
        let (asked, asked_reference) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
        let check = |seen: &RefCell<Vec<String>>, connection: &ModelConnection| {
            seen.borrow_mut().push(connection.id.as_str().to_owned());
            connection.id.as_str().len() % 2 == parity
        };
        let summaries = crate::pools::summarize(&catalog, |c| check(&asked, c));
        let reference = reference_summarize(&catalog, |c| check(&asked_reference, c));
        assert_eq!(summaries, reference);
        assert_eq!(asked.into_inner(), asked_reference.into_inner());
    }
}

/// Each connection's kind and every label equal the reference. Output: none.
#[test]
fn the_plugin_member_kinds_and_labels_equal_the_reference() {
    for connection in connections() {
        assert_eq!(
            MemberKind::of(&connection),
            MemberKind::reference_of(&connection),
            "{}",
            connection.id.as_str()
        );
    }
    for kind in [
        MemberKind::Chatgpt,
        MemberKind::Claude,
        MemberKind::ApiKey,
        MemberKind::Url,
        MemberKind::Local,
        MemberKind::Other,
    ] {
        assert_eq!(kind.label(), kind.reference_label());
    }
    for status in [
        MemberStatus::SignedIn,
        MemberStatus::NotSignedIn,
        MemberStatus::SetUp,
    ] {
        assert_eq!(status.label(), status.reference_label());
    }
}

/// A keyless loopback endpoint reads as a local model whatever the case of its host, the
/// bracketed IPv6 loopback too, and an unparseable URL reads as a URL. Output: none.
#[test]
fn a_local_endpoint_reads_local_whatever_its_case() {
    let none = ModelAuthentication::None {};
    for (url, wanted) in [
        ("http://LOCALHOST:11434", MemberKind::Local),
        ("http://[::1]:1", MemberKind::Local),
        ("not a url", MemberKind::Url),
    ] {
        let connection = model("probe", "aider", none.clone(), http(url));
        assert_eq!(MemberKind::of(&connection), wanted, "{url}");
        assert_eq!(MemberKind::reference_of(&connection), wanted, "{url}");
    }
}
