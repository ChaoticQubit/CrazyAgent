use super::*;
use crate::install::tests::{Memory, drain_one};
use alloc::vec;
use sdk::generated::process::Installer;

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: String::from(code),
    }
}

fn pinned() -> Memory {
    Memory {
        pinned: true,
        ..Memory::default()
    }
}

#[test]
fn the_status_names_what_is_found_and_what_the_app_can_install() {
    let tools = status(&mut pinned()).unwrap();
    let seen: Vec<(&str, Option<&str>, bool)> = tools
        .iter()
        .map(|tool| (tool.id.as_str(), tool.path.as_deref(), tool.installable))
        .collect();
    assert_eq!(
        seen,
        [
            ("uv", None, true),
            ("node", None, true),
            ("git", Some("/usr/bin/git"), false),
        ]
    );
    let bare = status(&mut Memory::default()).unwrap();
    assert!(bare.iter().all(|tool| !tool.installable));
}

#[test]
fn a_tool_install_runs_the_pinned_archive_through_the_shared_queue() {
    let mut memory = pinned();
    start(&mut memory, "node").unwrap();
    start(&mut memory, "uv").unwrap();
    assert_eq!(memory.queued, vec!["setup:node", "setup:uv"]);
    assert_eq!(start(&mut memory, "node"), Err(failed("installer_queued")));
    assert_eq!(drain_one(&mut memory).id, "node");
    assert_eq!(drain_one(&mut memory).id, "uv");
    let ran: Vec<_> = memory
        .started
        .iter()
        .map(|recipe| (recipe.installer, recipe.version.as_deref()))
        .collect();
    assert_eq!(
        ran,
        [
            (Installer::NodeArchive, Some("node-1")),
            (Installer::UvRelease, Some("uv-1")),
        ]
    );
}

#[test]
fn a_tool_with_no_pin_ends_unavailable_and_git_is_never_queued() {
    let mut memory = Memory::default();
    start(&mut memory, "uv").unwrap();
    let ended = drain_one(&mut memory);
    assert_eq!(ended.code.as_deref(), Some("installer_unavailable"));
    assert!(memory.started.is_empty());
    assert_eq!(start(&mut memory, "git"), Err(failed(NO_INSTALLER)));
    assert_eq!(
        start(&mut memory, "codex"),
        Err(failed("installer_unknown"))
    );
}
