use super::*;
use crate::install::tests::{Memory, drain_one};
use alloc::format;
use alloc::vec;
use sdk::generated::process::{InstallVerb, Installer};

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
            ("graphify", None, true),
            ("headroom", None, true),
            ("context-mode", None, true),
            ("powershell", None, true),
            ("git", Some("/usr/bin/git"), false),
        ]
    );
}

#[test]
fn powershell_is_not_listed_where_it_is_neither_found_nor_offered() {
    let bare = status(&mut Memory::default()).unwrap();
    assert!(bare.iter().all(|tool| !tool.installable));
    let ids: Vec<&str> = bare.iter().map(|tool| tool.id.as_str()).collect();
    assert_eq!(
        ids,
        ["uv", "node", "graphify", "headroom", "context-mode", "git"]
    );
}

#[test]
fn a_missing_tool_names_the_owners_own_copy() {
    let mut memory = pinned();
    memory.owned = Some("uv");
    let tools = status(&mut memory).unwrap();
    let other: Vec<(&str, &str)> = tools
        .iter()
        .filter_map(|tool| Some((tool.id.as_str(), tool.other.as_deref()?)))
        .collect();
    assert_eq!(other, [("uv", "/home/me/.local/bin/uv")]);
}

#[test]
fn a_tool_install_runs_the_pinned_archive_through_the_shared_queue() {
    let mut memory = pinned();
    start(&mut memory, "node").unwrap();
    start(&mut memory, "uv").unwrap();
    start(&mut memory, "powershell").unwrap();
    assert_eq!(
        memory.queued,
        vec!["setup:node", "setup:uv", "setup:powershell"]
    );
    assert_eq!(start(&mut memory, "node"), Err(failed("installer_queued")));
    assert_eq!(drain_one(&mut memory).id, "node");
    assert_eq!(drain_one(&mut memory).id, "uv");
    assert_eq!(drain_one(&mut memory).id, "powershell");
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
            (Installer::PowershellArchive, Some("powershell-1")),
        ]
    );
}

#[test]
fn a_python_tool_is_named_by_package_and_pinned_version_only() {
    let mut memory = pinned();
    for (id, package) in [("graphify", "graphifyy"), ("headroom", "headroom-ai")] {
        start(&mut memory, id).unwrap();
        assert_eq!(drain_one(&mut memory).id, id);
        let recipe = memory.started.pop().expect("one install ran");
        let version = format!("{id}-1");
        assert_eq!(
            (
                recipe.installer,
                recipe.name.as_str(),
                recipe.version.as_deref()
            ),
            (Installer::UvTool, package, Some(version.as_str()))
        );
        let others = [&recipe.python, &recipe.lock, &recipe.target, &recipe.sha256];
        assert!(others.iter().all(|field| field.is_none()));
    }
}

#[test]
fn the_npm_tool_is_named_by_package_and_pinned_version_only() {
    let mut memory = pinned();
    start(&mut memory, "context-mode").unwrap();
    assert_eq!(drain_one(&mut memory).id, "context-mode");
    let recipe = memory.started.pop().expect("one install ran");
    assert_eq!(
        (
            recipe.installer,
            recipe.name.as_str(),
            recipe.verb,
            recipe.version.as_deref()
        ),
        (
            Installer::NpmGlobal,
            "context-mode",
            Some(InstallVerb::Install),
            Some("context-mode-1")
        )
    );
    let others = [&recipe.python, &recipe.lock, &recipe.target, &recipe.sha256];
    assert!(others.iter().all(|field| field.is_none()));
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

#[test]
fn only_a_tool_the_app_keeps_for_itself_is_removed_by_its_package() {
    let mut memory = pinned();
    for id in ["uv", "node", "git", "codex", "nothing"] {
        assert!(remove(&mut memory, id).is_err(), "{id}");
    }
    let wanted = [
        ("graphify", Installer::UvTool, "graphifyy"),
        ("headroom", Installer::UvTool, "headroom-ai"),
        ("context-mode", Installer::NpmGlobal, "context-mode"),
        ("powershell", Installer::PowershellArchive, "powershell"),
    ];
    for (id, installer, package) in wanted {
        remove(&mut memory, id).expect(id);
        assert_eq!(start(&mut memory, id), Err(failed("installer_queued")));
        assert!(drain_one(&mut memory).ok);
        let recipe = memory.started.last().expect("ran");
        assert_eq!(
            (recipe.installer, recipe.name.as_str()),
            (installer, package)
        );
        assert_eq!(
            (recipe.verb, &recipe.version),
            (Some(InstallVerb::Remove), &None)
        );
        start(&mut memory, id).expect("installed again");
        drain_one(&mut memory);
    }
}

#[test]
fn a_skipped_step_is_kept_once_and_in_the_apps_order() {
    let mut memory = pinned();
    assert!(skipped(&mut memory).unwrap().is_empty());
    skip(&mut memory, "accounts").unwrap();
    skip(&mut memory, "tools").unwrap();
    skip(&mut memory, "accounts").unwrap();
    assert_eq!(skipped(&mut memory).unwrap(), ["tools", "accounts"]);
}

#[test]
fn the_profile_step_can_be_skipped_and_leads_the_others() {
    let mut memory = pinned();
    skip(&mut memory, "tools").unwrap();
    skip(&mut memory, "profile").unwrap();
    assert_eq!(skipped(&mut memory).unwrap(), ["profile", "tools"]);
}

#[test]
fn a_step_the_app_does_not_have_is_not_stored() {
    let mut memory = pinned();
    for step in ["", "tool", "tools\naccounts"] {
        assert_eq!(
            skip(&mut memory, step),
            Err(failed(STEP_UNKNOWN)),
            "{step:?}"
        );
    }
    assert!(skipped(&mut memory).unwrap().is_empty());
}
