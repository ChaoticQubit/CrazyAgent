use super::*;
use alloc::vec;

#[test]
fn a_pool_lists_its_known_members_and_counts_them_by_kind() {
    let link = |id, harness, auth, endpoint| Connection {
        id,
        harness,
        auth,
        endpoint,
    };
    let http = |host| Endpoint::Http { host };
    let connections = [
        link("a", "claude-code", Auth::NativeManaged, Endpoint::Other),
        link("b", "codex", Auth::NativeManaged, Endpoint::Other),
        link("c", "x", Auth::ApiKey, http(None)),
        link("d", "x", Auth::NoKey, http(Some("localhost"))),
        link("e", "x", Auth::NoKey, http(None)),
        link("f", "x", Auth::Other, Endpoint::Other),
        link("g", "codex", Auth::NativeManaged, Endpoint::Other),
    ];
    let pools = [
        Pool {
            id: "p",
            name: Some("Work"),
            members: &["e", "c", "gone", "a", "g", "b", "c", "d", "f"],
        },
        Pool {
            id: "q",
            name: None,
            members: &["gone"],
        },
    ];
    let got = summarize(&connections, &pools, |at| at == 1);
    assert_eq!(got[0].name, "Work");
    assert_eq!(
        got[0].summary,
        "2 ChatGPT, 1 Claude, 2 API keys, 1 URL, 1 Local model, 1 Other"
    );
    let seen: Vec<(usize, MemberStatus)> = got[0]
        .members
        .iter()
        .map(|member| (member.connection, member.status))
        .collect();
    let (none, set, yes) = (
        MemberStatus::NotSignedIn,
        MemberStatus::SetUp,
        MemberStatus::SignedIn,
    );
    assert_eq!(
        seen,
        vec![
            (4, set),
            (2, set),
            (0, none),
            (6, none),
            (1, yes),
            (2, set),
            (3, set),
            (5, set),
        ]
    );
    assert_eq!(
        (got[1].name.as_str(), got[1].summary.as_str()),
        ("q", "No accounts")
    );
    assert!(got[1].members.is_empty());
}
