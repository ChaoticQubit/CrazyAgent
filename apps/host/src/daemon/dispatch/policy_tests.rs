use super::tests::over;
use super::{Dispatch, Phase};
use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
use kernel_storage::fs_home::home;
use serde_json::{Value, json};
use std::fs;
use std::sync::Arc;

use crate::gateway::bundled_grants;
use crate::projects_served_tests::owner_confirmed;
use crate::serving::Serving;
use crate::store;

fn asked(dispatch: &Dispatch, plugin: &'static str, capability: &str, input: &Value) -> Value {
    let confirmed = (capability.starts_with("project_policy.save")
        || capability == "projects.remove"
        || capability == "app_settings.switch_plugin")
        .then(|| owner_confirmed(capability));
    let input = input.to_string();
    let reply = dispatch.call(plugin, Phase::Act, capability, input.as_bytes(), confirmed);
    serde_json::from_slice(&reply).expect("a reply")
}

#[test]
fn an_added_project_starts_on_its_own_branch_and_keeps_a_saved_choice() {
    let root = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let folder = projects.path().canonicalize().unwrap();
    fs::create_dir(folder.join("alpha")).unwrap();
    let dispatch = over(root.path(), bundled_grants(), &Arc::new(Serving::new()));
    let mut db = store::open(root.path()).unwrap();
    let tx = db.transaction().unwrap();
    home::set_home(&tx, &folder).unwrap();
    tx.commit().unwrap();
    let adopt = json!({"folder": "alpha"});
    let added = asked(&dispatch, "projects-ui", "projects.adopt", &adopt);
    let id = added["output"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{added}"));
    let held = |dispatch: &Dispatch| {
        let got = asked(
            dispatch,
            "project-ui",
            "project_policy.get",
            &json!({"project": id}),
        );
        let text = got["output"]["policy"]
            .as_str()
            .unwrap_or_else(|| panic!("{got}"));
        serde_json::from_str::<AgentPolicy>(text).expect("a policy")
    };
    let expected = match AgentAccess::NEW_PROJECT.unavailable() {
        None => AgentAccess::NEW_PROJECT,
        Some(_) => AgentAccess::Sandboxed,
    };
    assert_eq!(held(&dispatch).access, expected);
    let lowered = json!({
        "project": id, "policy": r#"{"access":"sandboxed","toolchains":[]}"#,
        "read_paths": [], "hidden_paths": [], "version": "1",
    });
    let saved = asked(&dispatch, "project-ui", "project_policy.save", &lowered);
    assert_eq!(saved["output"], "2", "{saved}");
    asked(&dispatch, "projects-ui", "projects.adopt", &adopt);
    assert_eq!(held(&dispatch).access, AgentAccess::Sandboxed);
}

#[cfg(unix)]
#[test]
fn a_removed_projects_notes_go_with_it_also_while_memory_is_off() {
    use crate::agents::desk::{Desk, HostDesk};
    use sdk::launch::{Asked, Role};

    let root = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let folder = projects.path().canonicalize().unwrap();
    fs::create_dir(folder.join("alpha")).unwrap();
    let serving = Arc::new(Serving::new());
    let dispatch = over(root.path(), bundled_grants(), &serving);
    let mut db = store::open(root.path()).unwrap();
    let tx = db.transaction().unwrap();
    home::set_home(&tx, &folder).unwrap();
    tx.commit().unwrap();
    let adopt = json!({"folder": "alpha"});
    let added = asked(&dispatch, "projects-ui", "projects.adopt", &adopt);
    let id = added["output"]["id"].as_str().expect("an id").to_owned();
    for (project, text) in [(json!(id), "The old one."), (Value::Null, "Everywhere.")] {
        let note = json!({"project": project, "text": text});
        let added = asked(&dispatch, "memory-ui", "memory.add", &note);
        assert!(added.get("output").is_some(), "{added}");
    }
    let off = json!({"id": "memory", "on": false, "stop_runs": false});
    let switched = asked(&dispatch, "settings-ui", "app_settings.switch_plugin", &off);
    assert!(switched.get("output").is_some(), "{switched}");

    let removal = json!({"project": id});
    let removed = asked(&dispatch, "project-ui", "projects.remove", &removal);
    assert_eq!(removed["output"], true, "{removed}");

    let on = json!({"id": "memory", "on": true, "stop_runs": false});
    asked(&dispatch, "settings-ui", "app_settings.switch_plugin", &on);
    let again = asked(&dispatch, "projects-ui", "projects.adopt", &adopt);
    assert_eq!(again["output"]["id"], id.as_str(), "{again}");
    let desk = HostDesk::new(root.path().to_path_buf(), serving);
    let launch = Asked {
        project: &id,
        harness: "codex",
        role: Role::Agent,
    };
    let told = desk.bundle(&launch).expect("a bundle").sections;
    let told: Vec<String> = told.into_iter().map(|section| section.text).collect();
    assert_eq!(told, ["- Everywhere."]);
}
