use super::plugins::words;
use super::tests::call;
use crate::daemon::dispatch::{Dispatch, Phase};
use crate::gateway::bundled_grants;
use crate::projects_served_tests::owner_confirmed;
use crate::serving::Serving;
use crate::store;
use crate::switches::HostSwitches;
use bus_gateway::Grants;
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use sdk::Tier;
use sdk::generated::settings::{self, PluginRow, PluginState};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

fn over(root: &Path, grants: &'static Grants) -> Dispatch {
    let writer = store::open(root).unwrap();
    let switches = HostSwitches::load(&writer);
    let serving = Arc::new(Serving::new());
    Dispatch::new(root.to_path_buf(), grants, switches, writer, serving)
}

fn reply(dispatch: &Dispatch, plugin: &'static str, capability: &str, input: Value) -> Value {
    let proof = capability
        .ends_with("switch_plugin")
        .then(|| owner_confirmed("app_settings.switch_plugin"));
    let input = input.to_string();
    let out = dispatch.call(plugin, Phase::Act, capability, input.as_bytes(), proof);
    serde_json::from_slice(&out).unwrap()
}

fn switch(dispatch: &Dispatch, id: &str, on: bool, stop_runs: bool) -> Value {
    let input = json!({"id": id, "on": on, "stop_runs": stop_runs});
    reply(dispatch, "settings-ui", "app_settings.switch_plugin", input)
}

fn rows(dispatch: &Dispatch) -> Vec<PluginRow> {
    let input = json!({"after": null});
    let page = reply(dispatch, "settings-ui", "settings.plugins", input);
    assert!(page["output"].is_object(), "{page}");
    let page: settings::PluginPage = serde_json::from_value(page["output"].clone()).unwrap();
    assert!(!page.more && !page.advanced && !page.essential_unlocked);
    page.plugins
}

fn row(dispatch: &Dispatch, id: &str) -> PluginRow {
    rows(dispatch).into_iter().find(|row| row.id == id).unwrap()
}

#[test]
fn the_list_holds_every_bundled_plugin_with_a_name_and_plain_words() {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), bundled_grants());
    let listed = rows(&dispatch);
    assert_eq!(listed.len(), BUNDLED_GRANTS.len());
    for row in &listed {
        assert!(
            row.name != row.id && row.state == PluginState::On,
            "{}",
            row.id
        );
    }
    for grant in &BUNDLED_GRANTS {
        for permission in grant.permissions {
            assert!(words(permission).is_some(), "no words for {permission}");
        }
    }
    assert!(row(&dispatch, "settings-ui").essential);
    assert!(row(&dispatch, "projects").essential);
    assert!(!row(&dispatch, "usage-ui").essential);
    let github = row(&dispatch, "github");
    assert!(
        github.used_by.contains(&"GitHub pages".to_owned()),
        "{:?}",
        github.used_by
    );
}

#[test]
fn a_switched_off_plugin_is_refused_on_its_next_call_until_switched_on() {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), bundled_grants());
    let counts = |dispatch: &Dispatch| {
        reply(
            dispatch,
            "usage-ui",
            "projects.list",
            json!({"after": null, "limit": 10}),
        )
    };
    let served = counts(&dispatch);
    assert!(served["output"].is_object(), "{served}");
    assert_eq!(
        switch(&dispatch, "usage-ui", false, false),
        json!({"output": null})
    );
    assert_eq!(counts(&dispatch)["refusal"]["kind"], "plugin_off");
    assert_eq!(row(&dispatch, "usage-ui").state, PluginState::Off);
    drop(dispatch);
    let restarted = over(root.path(), bundled_grants());
    assert_eq!(row(&restarted, "usage-ui").state, PluginState::Off);
    assert_eq!(
        switch(&restarted, "usage-ui", true, false),
        json!({"output": null})
    );
    assert!(counts(&restarted)["output"].is_object());
}

#[test]
fn an_essential_plugin_an_unknown_one_and_stopping_runs_are_refused() {
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), bundled_grants());
    let stay_on = [
        "projects",
        "app-settings",
        "settings-ui",
        "keys-help",
        "terminals-ui",
    ];
    for id in stay_on {
        let refused = switch(&dispatch, id, false, false);
        assert_eq!(refused["refusal"]["code"], "app_plugin_essential", "{id}");
    }
    let unknown = switch(&dispatch, "stranger", false, false);
    assert_eq!(unknown["refusal"]["code"], "app_plugin_not_found");
    let stopping = switch(&dispatch, "usage-ui", false, true);
    assert_eq!(stopping["refusal"]["code"], "cap_provider_absent");
    assert!(
        rows(&dispatch)
            .iter()
            .all(|row| row.state == PluginState::On)
    );
}

#[test]
fn only_the_settings_pages_may_switch_a_plugin() {
    let grants = Box::leak(Box::new(
        Grants::new_serving(
            &[
                ("app-settings", Tier::T2, &["settings.write"]),
                ("guide-ui", Tier::T3, &["app_settings.write"]),
            ],
            &[("app_settings", "app-settings")],
            &PERMISSIONS,
        )
        .unwrap(),
    ));
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), grants);
    let input = json!({"id": "usage-ui", "on": false, "stop_runs": false});
    let refused = reply(&dispatch, "guide-ui", "app_settings.switch_plugin", input);
    assert_eq!(refused["refusal"]["code"], "app_plugin_caller", "{refused}");
}

#[test]
fn a_first_run_or_guide_page_saves_only_its_own_setting() {
    let grants = Box::leak(Box::new(
        Grants::new_serving(
            &[
                ("app-settings", Tier::T2, &["settings.write"]),
                ("first-run-ui", Tier::T3, &["app_settings.write"]),
                ("guide-ui", Tier::T3, &["app_settings.write"]),
            ],
            &[("app_settings", "app-settings")],
            &PERMISSIONS,
        )
        .unwrap(),
    ));
    let root = tempfile::tempdir().unwrap();
    let dispatch = over(root.path(), grants);
    let profile = json!({"profile": {
        "name": "Ada", "role": "", "bio": "", "preferred_stack": [],
        "detail": "terse", "initiative": "ask_first",
    }});
    let hide = json!({"hide": true});
    let quit = json!({"settings": {"on_quit": "stop", "left_running": "never", "hours": 8}});
    let code = |caller: &'static str, verb: &str, input: &serde_json::Value| {
        reply(&dispatch, caller, verb, input.clone())["refusal"]["code"].clone()
    };
    for (caller, verb, input) in [
        ("first-run-ui", "app_settings.hide_guide", &hide),
        ("first-run-ui", "app_settings.save_quit", &quit),
        ("guide-ui", "app_settings.save_profile", &profile),
        ("guide-ui", "app_settings.save_quit", &quit),
    ] {
        assert_eq!(
            code(caller, verb, input),
            "app_plugin_caller",
            "{caller} {verb}"
        );
    }
    for (caller, verb, input) in [
        ("first-run-ui", "app_settings.save_profile", &profile),
        ("guide-ui", "app_settings.hide_guide", &hide),
    ] {
        assert_eq!(
            code(caller, verb, input),
            serde_json::Value::Null,
            "{caller} {verb}"
        );
    }
}

#[test]
fn a_read_of_the_list_writes_nothing() {
    let (_temp, mut db) = super::tests::store();
    kernel_plugin_host::store::initialize(&db).unwrap();
    let page = call(&mut db, |host| settings::plugins(host, None)).unwrap();
    assert_eq!(page.plugins.len(), BUNDLED_GRANTS.len());
    let written: i64 = db
        .query_row("SELECT COUNT(*) FROM app_plugin_state", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(written, 0);
}

#[test]
fn the_permission_to_add_what_the_owner_confirmed_names_hooks_and_skills() {
    assert_eq!(
        words("packs.confirm"),
        Some("Approve hooks and import skills")
    );
}
