use super::*;
use std::fs;

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn settings_an_earlier_server_left_cannot_turn_ai_on_or_add_an_extension() {
    let held = tempfile::tempdir().unwrap();
    let folder = held.path().join("project");
    let server_data = folder.join("server-data");
    let machine = machine_folder(&server_data);
    fs::create_dir_all(&machine).unwrap();
    let outside = held.path().join("outside.json");
    fs::write(&outside, "kept").unwrap();
    std::os::unix::fs::symlink(&outside, machine.join("settings.json")).unwrap();

    let written = write(&folder, &server_data, AgentAccess::Sandboxed, None).unwrap();

    let settings = read(&written.machine);
    assert_eq!(settings["chat.disableAIFeatures"], json!(true));
    assert_eq!(settings["chat.agent.enabled"], json!(false));
    assert_eq!(settings["telemetry.telemetryLevel"], json!("off"));
    assert_eq!(
        settings["workbench.trustedDomains.promptInTrustedWorkspace"],
        json!(true)
    );
    let manifest: Value = serde_json::from_str(BUILT_IN).unwrap();
    assert_eq!(
        settings["extensions.allowed"],
        json!({ "crazyagent.crazyagent-ide": [manifest["version"]] })
    );
    assert_eq!(read(&written.locked), Value::Object(locked()));
    assert_eq!(fs::read_to_string(outside).unwrap(), "kept");
}

#[test]
fn a_change_of_white_space_alone_shows_in_every_diff() {
    let key = "diffEditor.ignoreTrimWhitespace";
    assert_eq!(workspace_keys().get(key), Some(&json!(false)));
    assert_eq!(locked().get(key), Some(&json!(false)));
}

#[test]
fn a_shell_of_the_server_ends_with_the_window_that_shows_it() {
    assert_eq!(
        locked().get("terminal.integrated.enablePersistentSessions"),
        Some(&json!(false))
    );
}

#[test]
fn a_linked_settings_folder_is_refused() {
    let held = tempfile::tempdir().unwrap();
    let folder = held.path().join("project");
    let server_data = folder.join("server-data");
    let elsewhere = held.path().join("elsewhere");
    fs::create_dir_all(&server_data).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, user_data(&server_data)).unwrap();
    assert_eq!(
        write(&folder, &server_data, AgentAccess::Sandboxed, None),
        Err("editor_settings_unwritable")
    );
    assert_eq!(fs::read_dir(elsewhere).unwrap().count(), 0);
}

#[test]
fn the_page_defaults_hold_every_locked_key() {
    let defaults = page_defaults();
    for (key, value) in locked() {
        assert_eq!(defaults.get(&key), Some(&value), "{key}");
    }
    assert_eq!(
        defaults["workbench.preferredDarkColorTheme"],
        "CrazyAgent Dark"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn a_new_terminal_is_one_of_the_extensions_at_the_projects_level_and_no_shell_of_the_server() {
    let manifest: Value = serde_json::from_str(BUILT_IN).unwrap();
    let offered = manifest["contributes"]["terminal"]["profiles"]
        .as_array()
        .unwrap();
    for access in AgentAccess::ALL {
        let held = tempfile::tempdir().unwrap();
        let folder = held.path().join("project");
        let written = write(&folder, &folder.join("server-data"), access, None).unwrap();
        let settings = read(&written.machine);
        let default = &settings["terminal.integrated.defaultProfile.osx"];
        assert!(
            offered.iter().any(|profile| profile["title"] == *default),
            "{default} is no profile of the extension"
        );
        let listed = settings["terminal.integrated.profiles.osx"].as_object();
        assert!(listed.unwrap().values().all(Value::is_null));
        assert!(listed.unwrap().contains_key("zsh"));
        let task = &settings["terminal.integrated.automationProfile.osx"];
        assert!(Path::new(task["path"].as_str().unwrap()).is_absolute());
    }
}
