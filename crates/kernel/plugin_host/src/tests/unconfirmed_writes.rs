use super::{CONFIRMED, PERMISSIONS, UI_PERMISSIONS, ui_held};
use crate::generated::permissions::BUNDLED_GRANTS;
use std::path::Path;

/// The screen permissions on a stem with confirmed verbs that still write without the
/// owner's confirmation: each with exactly those verbs and why a screen may call them.
const UNCONFIRMED_WRITES: [(&str, &[&str], &str); 10] = [
    (
        "agent_desk.write",
        &[
            "agent_desk.accept",
            "agent_desk.interrupt",
            "agent_desk.open",
            "agent_desk.restart",
            "agent_desk.restore",
            "agent_desk.save_cleanup",
            "agent_desk.save_graph",
            "agent_desk.send",
            "agent_desk.start",
            "agent_desk.stop",
            "agent_desk.undo",
            "agent_desk.update",
        ],
        "work in an agent's own copy that its screen can stop or undo; what destroys asks",
    ),
    (
        "app_settings.write",
        &[
            "app_settings.check_update",
            "app_settings.hide_guide",
            "app_settings.lock_advanced",
            "app_settings.save_notify",
            "app_settings.save_profile",
            "app_settings.save_quit",
            "app_settings.save_when_off",
        ],
        "preferences, a read of the newest version and turning Advanced off; what widens \
         access or changes which code runs asks",
    ),
    (
        "harness.write",
        &["harness.sign_in_cancel", "harness.sign_in_code"],
        "steps of a sign-in the owner already confirmed",
    ),
    (
        "mcp.write",
        &[
            "mcp.add",
            "mcp.change",
            "mcp.check",
            "mcp.forget_secret",
            "mcp.remove",
            "mcp.restore_tools",
            "mcp.save_secret",
            "mcp.set_on",
            "mcp.switch_tool",
        ],
        "the owner's list of servers; a server added or changed reaches no agent until the owner \
         approves it, and a key is kept only as the owner types it in the app's own dialog",
    ),
    (
        "model.write",
        &[
            "model.add",
            "model.check",
            "model.check_limits",
            "model.local_models",
            "model.remove",
            "model.remove_pool",
            "model.rename",
            "model.save_pool",
            "model.set_live_master",
            "model.set_money",
            "model.set_plan",
            "model.set_provider_retry",
            "model.set_reset",
            "model.set_strategy",
            "model.spend_reset_now",
        ],
        "the owner's own account settings; a click spends a reset only under their One click, \
         and using one otherwise or loosening that asks",
    ),
    (
        "github.account",
        &[
            "github.cancel_sign_in",
            "github.save_token",
            "github.sign_in",
            "github.sign_out",
        ],
        "signing this app in and out; the code is approved on GitHub's own page and a token is \
         pasted into the frame's sheet",
    ),
    (
        "github.clone",
        &["github.repos_load"],
        "lists the signed-in account's repositories and changes nothing",
    ),
    (
        "github.publish",
        &[
            "github.answer_prompt",
            "github.owners_load",
            "github.prompt_load",
            "github.publish_continue",
            "github.publish_discard",
            "github.publish_exclude",
            "github.publish_recheck",
            "github.publish_start",
            "github.rules_load",
            "github.save_defaults",
        ],
        "these read, or keep the app's own records; nothing is written to the project or sent \
         to GitHub beyond what the owner approved on the publish sheet, which the github \
         plugin's own tests hold",
    ),
    (
        "packs.write",
        &[
            "packs.add_skill",
            "packs.find_skills",
            "packs.leave_folder",
            "packs.look_skills",
            "packs.remove_hooks",
            "packs.remove_skill",
            "packs.switch_hook",
            "packs.switch_skill",
        ],
        "a skill's folder is picked in the app's own dialog and is read, not run; a hook runs only \
         after the owner approved its command, and these switch or remove what was approved; \
         looking for or at the owner's own skills copies none, and importing them asks",
    ),
    (
        "projects.write",
        &[
            "projects.adopt",
            "projects.overview_accept",
            "projects.overview_reject",
            "projects.overview_save",
            "projects.rename",
            "projects.roadmap_accept",
            "projects.roadmap_reject",
            "projects.save_command_mode",
            "projects.save_refresh",
            "projects.save_setup",
        ],
        "the owner's own project records and pages, edited in place",
    ),
];

/// The names of every capability its `.cap` file declares as a write, one access line read
/// for each row of the permission table. Output: the names.
pub(crate) fn write_capabilities() -> std::collections::BTreeSet<String> {
    let caps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk/caps");
    let mut writes = std::collections::BTreeSet::new();
    let mut read = 0;
    for entry in std::fs::read_dir(caps).expect("the caps folder is read") {
        let path = entry.expect("a caps entry is read").path();
        if path.extension().is_none_or(|extension| extension != "cap") {
            continue;
        }
        let mut name = None;
        for line in std::fs::read_to_string(path)
            .expect("a cap file is read")
            .lines()
        {
            if let Some(header) = line.strip_prefix("capability ") {
                name = header.split_once('(').map(|(name, _)| name.to_owned());
            } else if let Some(access) = line.strip_prefix("  access: ") {
                let name = name.take().expect("one access line follows a capability");
                assert!(matches!(access, "read" | "write"), "{name}: {access}");
                read += 1;
                if access == "write" {
                    writes.insert(name);
                }
            }
        }
    }
    assert_eq!(read, PERMISSIONS.len());
    writes
}

#[test]
fn a_ui_write_on_a_stem_with_confirmed_verbs_is_confirmed_or_listed_with_its_reason() {
    let writes = write_capabilities();
    let mut listed = 0;
    for allowed in UI_PERMISSIONS {
        let stem = |name: &str| name.split_once('.').map(|(stem, _)| stem.to_owned());
        if !CONFIRMED.iter().any(|name| stem(name) == stem(allowed)) {
            continue;
        }
        let mut unconfirmed: Vec<&str> = PERMISSIONS
            .iter()
            .filter(|row| row.needs == allowed && writes.contains(row.name))
            .map(|row| row.name)
            .filter(|name| !CONFIRMED.contains(name))
            .collect();
        unconfirmed.sort_unstable();
        let entry = UNCONFIRMED_WRITES
            .iter()
            .find(|(word, ..)| *word == allowed);
        let expected = entry.map_or(&[][..], |(_, names, reason)| {
            assert!(!reason.is_empty(), "{allowed}");
            listed += 1;
            names
        });
        assert_eq!(unconfirmed, expected, "{allowed}");
    }
    assert_eq!(listed, UNCONFIRMED_WRITES.len());
}

#[test]
fn a_ui_manifest_gets_the_github_sign_in_and_nothing_else_that_writes() {
    for word in ["github.write", "github.drain"] {
        assert_eq!(ui_held(word), Err("plugin_manifest_not_allowed"), "{word}");
    }
    let mut account: Vec<&str> = PERMISSIONS
        .iter()
        .filter(|row| row.needs == "github.account")
        .map(|row| row.name)
        .collect();
    account.sort_unstable();
    assert_eq!(
        account,
        [
            "github.cancel_sign_in",
            "github.save_token",
            "github.sign_in",
            "github.sign_out",
        ]
    );
}

#[test]
fn publishing_asks_the_owner_before_it_sends_and_before_it_changes_a_rule() {
    for name in ["github.publish_approve", "github.set_rule"] {
        let row = PERMISSIONS.iter().find(|row| row.name == name);
        assert_eq!(row.map(|row| row.needs), Some("github.publish"), "{name}");
        assert!(CONFIRMED.contains(&name), "{name} asks the owner");
    }
}

#[test]
fn cloning_has_a_screen_word_of_its_own_held_by_the_github_page_and_home() {
    let mut cloning: Vec<&str> = PERMISSIONS
        .iter()
        .filter(|row| row.needs == "github.clone")
        .map(|row| row.name)
        .collect();
    cloning.sort_unstable();
    assert_eq!(
        cloning,
        [
            "github.clone",
            "github.clone_status",
            "github.repos",
            "github.repos_load"
        ]
    );
    assert!(
        CONFIRMED.contains(&"github.clone"),
        "a clone asks the owner"
    );
    let holders: Vec<&str> = BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.permissions.contains(&"github.clone"))
        .map(|grant| grant.plugin)
        .collect();
    assert_eq!(holders, ["github-ui", "projects-ui"]);
}

#[test]
fn publishing_is_held_by_the_github_page_new_project_and_found_folders() {
    let holders: Vec<&str> = BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.permissions.contains(&"github.publish"))
        .map(|grant| grant.plugin)
        .collect();
    assert_eq!(holders, ["dashboard-ui", "github-ui", "projects-ui"]);
}
