use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sdk::generated::mcp::{Draft, ServerState};
use sdk::launch::{Asked, Key, Role};

use super::*;
use crate::launch::given;
use crate::servers::tests::{Kept, code, command};
use crate::servers::{Form, add, approve, change, list};

fn keyed(run: &[&str], keys: &[&str]) -> Draft {
    Draft {
        keys: keys.iter().map(|key| key.to_string()).collect(),
        ..command(run)
    }
}

fn shown(store: &Kept) -> (ServerState, Vec<(String, bool)>) {
    let server = list(store, None).expect("listed").remove(0);
    let keys = server.keys.into_iter().map(|key| (key.name, key.saved));
    (server.state, keys.collect())
}

fn approve_with(store: &mut Kept, keys: &[&str]) -> Result<(), Refusal> {
    let server = list(store, None)?.remove(0);
    let form = Form {
        runs: server.runs,
        url: server.url,
        keys: keys.iter().map(|key| key.to_string()).collect(),
    };
    approve(store, "docs", form, None, server.version)
}

fn launched(store: &Kept) -> Vec<Vec<Key>> {
    let asked = Asked {
        project: "p1",
        harness: "codex",
        role: Role::Agent,
    };
    let bundle = given(store, &asked).expect("read");
    bundle
        .servers
        .into_iter()
        .map(|server| server.secrets)
        .collect()
}

fn docs(store: &mut Kept) {
    let draft = keyed(&["/bin/docs", "serve"], &["API_KEY", "other-key"]);
    add(store, "docs", None, draft).expect("added");
}

#[test]
fn approving_covers_the_key_names_and_changing_them_waits_for_a_new_approval() {
    let mut store = Kept::default();
    docs(&mut store);
    let refused = approve_with(&mut store, &["API_KEY"]);
    assert_eq!(code(refused), "mcp_server_changed");
    approve_with(&mut store, &["API_KEY", "other-key"]).expect("approved");
    assert_eq!(shown(&store).0, ServerState::Approved);
    let fewer = keyed(&["/bin/docs", "serve"], &["API_KEY"]);
    change(&mut store, "docs", fewer, 1).expect("changed");
    assert_eq!(shown(&store).0, ServerState::NeedsApproval);
    assert!(launched(&store).is_empty());
}

#[test]
fn a_key_is_saved_only_once_its_value_is_stored_and_its_name_is_never_used_again() {
    let mut store = Kept::default();
    docs(&mut store);
    approve_with(&mut store, &["API_KEY", "other-key"]).expect("approved");
    let first = begin(&mut store, "docs", "API_KEY", "/bin/docs serve").expect("begun");
    let unsaved = |name: &str| Key {
        name: name.to_string(),
        kept: None,
    };
    assert_eq!(
        launched(&store),
        [[unsaved("API_KEY"), unsaved("other-key")]]
    );
    stored(&mut store, "docs", &first).expect("stored");
    assert_eq!(launched(&store)[0][0].kept.as_deref(), Some(first.as_str()));
    assert!(shown(&store).1[0].1);
    assert_eq!(
        begin(&mut store, "docs", "API_KEY", "/bin/docs serve"),
        Ok(first.clone())
    );
    forget(&mut store, "docs", "API_KEY").expect("forgotten");
    assert_eq!(launched(&store)[0][0].kept, None);
    crate::servers::remove(&mut store, "docs").expect("removed");
    assert!(kept(&store, "docs").is_empty());
    docs(&mut store);
    let again = begin(&mut store, "docs", "API_KEY", "/bin/docs serve").expect("begun");
    assert_ne!(first, again);
}

#[test]
fn a_key_is_readied_only_for_the_server_as_the_owner_saw_it() {
    let mut store = Kept::default();
    docs(&mut store);
    for (name, reaches) in [("API_KEY", "/bin/docs"), ("NOT_ASKED", "/bin/docs serve")] {
        let refused = begin(&mut store, "docs", name, reaches).map(drop);
        assert_eq!(code(refused), "mcp_server_changed", "{name} {reaches}");
    }
    assert!(kept(&store, "docs").is_empty());
}

#[test]
fn a_key_name_that_is_no_variable_is_refused() {
    let mut store = Kept::default();
    let many: Vec<String> = (0..17).map(|at| alloc::format!("K{at}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    for (keys, refusal) in [
        (&["1KEY"][..], "mcp_key_name_invalid"),
        (&["A B"][..], "mcp_key_name_invalid"),
        (&["-x"][..], "mcp_key_name_invalid"),
        (&["A", "A"][..], "mcp_key_duplicate"),
        (&many[..], "mcp_key_limit"),
    ] {
        let added = add(&mut store, "x", None, keyed(&["/bin/x"], keys));
        assert_eq!(code(added), refusal, "{keys:?}");
    }
}

const ADDRESS: &str = "https://docs.example.com/mcp";

fn reached(keys: &[&str]) -> Draft {
    Draft {
        runs: None,
        url: Some(ADDRESS.into()),
        keys: keys.iter().map(|key| key.to_string()).collect(),
    }
}

#[test]
fn a_key_of_an_address_is_kept_for_exactly_that_address() {
    let mut store = Kept::default();
    let draft = reached(&["Authorization", "X-Api-Key"]);
    add(&mut store, "docs", None, draft).expect("added");
    approve_with(&mut store, &["Authorization", "X-Api-Key"]).expect("approved");
    for other in [
        "https://docs.example.com/other",
        "http://docs.example.com/mcp",
        "",
    ] {
        let refused = begin(&mut store, "docs", "Authorization", other);
        assert_eq!(code(refused.map(drop)), "mcp_server_changed", "{other}");
    }
    let name = begin(&mut store, "docs", "Authorization", ADDRESS).expect("readied");
    stored(&mut store, "docs", &name).expect("stored");
    let given = launched(&store).remove(0);
    let names: Vec<Option<String>> = given.into_iter().map(|key| key.kept).collect();
    assert_eq!(names, [Some(name), None]);
    let moved = Draft {
        url: Some("https://docs.example.com/v2".into()),
        ..reached(&["Authorization", "X-Api-Key"])
    };
    change(&mut store, "docs", moved, 1).expect("changed");
    assert!(shown(&store).1.iter().all(|(_, saved)| !saved));
}

#[test]
fn two_servers_at_one_address_keep_a_key_each() {
    let mut store = Kept::default();
    let kept = ["docs", "wiki"].map(|id| {
        add(&mut store, id, None, reached(&["Authorization"])).expect("added");
        let name = begin(&mut store, id, "Authorization", ADDRESS).expect("readied");
        stored(&mut store, id, &name).expect("stored");
        name
    });
    assert_ne!(kept[0], kept[1], "one value never takes the other's place");
    forget(&mut store, "docs", "Authorization").expect("forgotten");
    let again = begin(&mut store, "wiki", "Authorization", ADDRESS).expect("readied");
    assert_eq!(again, kept[1]);
}

#[test]
fn a_key_of_an_address_never_takes_a_header_of_the_request_itself() {
    let mut store = Kept::default();
    for name in [
        "Host",
        "content-length",
        "Mcp-Session-Id",
        "Proxy-Authorization",
        "Transfer_Encoding",
    ] {
        let added = add(&mut store, "x", None, reached(&[name]));
        assert_eq!(code(added), "mcp_key_header", "{name}");
    }
    for keys in [["X-Key", "x-key"], ["X-Key", "X_Key"]] {
        let added = add(&mut store, "x", None, reached(&keys));
        assert_eq!(code(added), "mcp_key_duplicate", "{keys:?}");
    }
    let run = keyed(&["/bin/x"], &["Host", "KEY", "key"]);
    add(&mut store, "x", None, run).expect("a command's variables");
}

#[test]
fn a_server_stored_before_keys_still_reads_as_approved() {
    let mut store = Kept::default();
    let old = br#"{"project":null,"form":{"runs":["/bin/x"],"url":null},"on":true,"off_in":[],"approved":{"runs":["/bin/x"],"url":null},"version":1}"#;
    store.put("server.docs", old.to_vec()).expect("stored");
    assert_eq!(shown(&store), (ServerState::Approved, Vec::new()));
}

#[test]
fn a_saved_key_does_not_follow_a_changed_command() {
    let mut store = Kept::default();
    docs(&mut store);
    let slot = begin(&mut store, "docs", "API_KEY", "/bin/docs serve").expect("readied");
    stored(&mut store, "docs", &slot).expect("stored");
    let same = keyed(&["/bin/docs", "serve"], &["API_KEY", "other-key"]);
    change(&mut store, "docs", same, 1).expect("unchanged");
    assert!(shown(&store).1[0].1, "nothing that runs differs");
    let other = keyed(&["/bin/other", "serve"], &["API_KEY", "other-key"]);
    change(&mut store, "docs", other, 1).expect("changed");
    approve_with(&mut store, &["API_KEY", "other-key"]).expect("approved");
    assert!(!shown(&store).1[0].1, "the new command has no value");
    assert_eq!(kept(&store, "docs"), []);
    let given = launched(&store);
    assert!(given.iter().flatten().all(|key| key.kept.is_none()));
}

#[test]
fn a_short_key_of_an_address_is_marked_until_it_is_saved_again() {
    let mut store = Kept::default();
    let url = "https://docs.example/mcp";
    let draft = Draft {
        runs: None,
        url: Some(url.to_string()),
        keys: Vec::from(["Authorization".to_string()]),
    };
    add(&mut store, "docs", None, draft).expect("added");
    assert_eq!(addressed(&store).expect("read").len(), 0);
    let kept = begin(&mut store, "docs", "Authorization", url).expect("begun");
    stored(&mut store, "docs", &kept).expect("stored");
    let all = Vec::from([("docs".to_string(), url.to_string(), kept.clone())]);
    assert_eq!(addressed(&store).expect("read"), all);
    let short = |store: &Kept| list(store, None).expect("listed")[0].keys[0].short;
    assert!(!short(&store));
    assert_eq!(measured(&mut store, "docs", &kept, true), Ok(true));
    assert_eq!(measured(&mut store, "docs", &kept, true), Ok(false));
    assert!(short(&store));
    stored(&mut store, "docs", &kept).expect("stored again");
    assert!(!short(&store));
}
