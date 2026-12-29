use alloc::string::{String, ToString};
use alloc::vec;

use sdk::generated::mcp::ServerCheck;

use super::*;
use crate::Listing;
use crate::servers::tests::{Kept, code, command};
use crate::servers::{Form, add, approve, change, list};

fn docs() -> Kept {
    let mut store = Kept::default();
    add(&mut store, "docs", None, command(&["/bin/docs"])).expect("added");
    let form = Form {
        runs: Some(vec!["/bin/docs".to_string()]),
        url: None,
        keys: vec![],
    };
    approve(&mut store, "docs", form, None, 1).expect("approved");
    store
}

fn shown(store: &Kept) -> Option<ServerCheck> {
    list(store, None).expect("listed").remove(0).check
}

#[test]
fn a_check_is_taken_once_and_its_tools_are_shown() {
    let mut store = docs();
    begin(&mut store, "docs").expect("begun");
    assert!(shown(&store).expect("shown").running);
    assert_eq!(code(begin(&mut store, "docs")), "mcp_check_running");
    let work = taken(&store, "docs").expect("read").expect("waiting");
    assert_eq!(work.runs, ["/bin/docs"]);
    let tools = vec![String::from("search")];
    let listing = Listing {
        tools: tools.clone(),
        cut: true,
    };
    finish(&mut store, "docs", work.check, Ok(listing)).expect("kept");
    let found = ServerCheck {
        running: false,
        problem: None,
        tools,
        cut: true,
    };
    assert_eq!(shown(&store), Some(found));
}

#[test]
fn a_server_changed_while_it_was_checked_keeps_no_result() {
    let mut store = docs();
    begin(&mut store, "docs").expect("begun");
    let work = taken(&store, "docs").expect("read").expect("waiting");
    change(&mut store, "docs", command(&["/bin/other"]), 1).expect("changed");
    finish(&mut store, "docs", work.check, Ok(Listing::default())).expect("dropped");
    assert_eq!(shown(&store), None);
    assert_eq!(code(begin(&mut store, "docs")), "mcp_server_changed");
}

#[test]
fn a_check_a_stopped_host_left_running_ends_with_a_reason() {
    let mut store = docs();
    begin(&mut store, "docs").expect("begun");
    abandon(&mut store).expect("ended");
    let check = shown(&store).expect("shown");
    assert!(!check.running);
    assert_eq!(check.problem.as_deref(), Some("the check was cut short"));
}

#[test]
fn a_server_removed_and_added_again_gets_no_answer_of_the_old_check() {
    let mut store = docs();
    begin(&mut store, "docs").expect("begun");
    let old = taken(&store, "docs").expect("read").expect("waiting");
    crate::servers::remove(&mut store, "docs").expect("removed");
    add(&mut store, "docs", None, command(&["/bin/docs"])).expect("added");
    let form = Form {
        runs: Some(vec!["/bin/docs".to_string()]),
        url: None,
        keys: vec![],
    };
    approve(&mut store, "docs", form, None, 1).expect("approved");
    begin(&mut store, "docs").expect("begun again");
    let stale = Listing {
        tools: vec![String::from("old")],
        cut: false,
    };
    finish(&mut store, "docs", old.check, Ok(stale)).expect("dropped");
    assert!(shown(&store).expect("shown").running);
}
