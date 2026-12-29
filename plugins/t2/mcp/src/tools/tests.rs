use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::*;
use crate::servers::tests::{Kept, code, command};
use crate::servers::{add, remove};

fn docs() -> Kept {
    let mut store = Kept::default();
    add(&mut store, "docs", None, command(&["/bin/docs"])).expect("added");
    store
}

fn told(store: &Kept, project: &str) -> Vec<(String, String)> {
    let off = off(store, ["docs"].into_iter(), project).expect("read");
    off.into_iter().map(|off| (off.server, off.tool)).collect()
}

fn pair(server: &str, tool: &str) -> (String, String) {
    (server.to_string(), tool.to_string())
}

#[test]
fn a_projects_switch_wins_over_the_app_wide_one() {
    let mut store = docs();
    switch(&mut store, "docs", None, "search", ToolState::Off).expect("off");
    switch(&mut store, "docs", Some("p1"), "search", ToolState::On).expect("on here");
    switch(&mut store, "docs", Some("p1"), "fetch", ToolState::Off).expect("off here");
    switch(&mut store, "crazyagent-team", None, "ask", ToolState::Off).expect("off");
    let ask = pair("crazyagent-team", "ask");
    assert_eq!(told(&store, "p1"), [pair("docs", "fetch"), ask.clone()]);
    assert_eq!(told(&store, "p2"), [pair("docs", "search"), ask]);
    switch(&mut store, "docs", Some("p1"), "search", ToolState::Inherit).expect("inherits");
    assert_eq!(
        told(&store, "p1")[..2],
        [pair("docs", "fetch"), pair("docs", "search")]
    );
}

#[test]
fn restoring_drops_one_scope_and_removing_a_server_drops_all() {
    let mut store = docs();
    switch(&mut store, "docs", None, "search", ToolState::Off).expect("off");
    switch(&mut store, "docs", Some("p1"), "fetch", ToolState::Off).expect("off here");
    restore(&mut store, "docs", None).expect("restored");
    assert_eq!(told(&store, "p1"), [pair("docs", "fetch")]);
    remove(&mut store, "docs").expect("removed");
    forget(&mut store, "docs").expect("forgotten");
    assert_eq!(told(&store, "p1"), []);
    let gone = switch(&mut store, "docs", None, "search", ToolState::Off);
    assert_eq!(code(gone), "mcp_server_missing");
}

#[test]
fn the_screen_lists_the_apps_own_tool_and_no_more_than_256_switches_are_kept() {
    let mut store = docs();
    let listed = list(&store, Some("p1")).expect("listed");
    assert_eq!(
        (listed[0].name.as_str(), listed[0].on, listed[0].here),
        ("ask", true, None)
    );
    for at in 0..SWITCHES_MAX {
        let tool = alloc::format!("t{at}");
        switch(&mut store, "docs", None, &tool, ToolState::Off).expect("kept");
    }
    let more = switch(&mut store, "docs", None, "one-more", ToolState::Off);
    assert_eq!(code(more), "mcp_tool_limit");
}
