use std::collections::BTreeSet;
use std::path::PathBuf;

use serde_json::Value;

const PERMISSIONS_ALLOWED: [&str; 1] = ["allow-shell-status"];
const CONNECT_ALLOWED: [&str; 3] = ["'self'", "ipc:", "http://ipc.localhost"];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn json(relative: &str) -> Value {
    let text = std::fs::read_to_string(root().join(relative)).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn csp() -> Vec<(String, Vec<String>)> {
    let config = json("tauri.conf.json");
    let text = config["app"]["security"]["csp"].as_str().unwrap();
    text.split(';')
        .map(|directive| {
            let mut words = directive.split_whitespace().map(str::to_owned);
            (words.next().unwrap(), words.collect())
        })
        .collect()
}

fn directive(name: &str) -> Vec<String> {
    csp()
        .into_iter()
        .find(|(found, _)| found == name)
        .unwrap_or_else(|| panic!("the CSP sets {name}"))
        .1
}

#[test]
fn the_capability_grants_only_the_allowlist_and_never_core_default() {
    let capability = json("capabilities/main.json");
    let granted: Vec<&str> = capability["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|permission| permission.as_str().expect("a permission is a plain id"))
        .collect();
    assert!(!granted.is_empty());
    for permission in &granted {
        assert!(
            PERMISSIONS_ALLOWED.contains(permission),
            "{permission} is outside the allowlist"
        );
        assert!(!permission.starts_with("core:"), "{permission}");
    }
    assert_eq!(capability["local"], true);
    assert!(capability.get("remote").is_none());
    assert_eq!(capability["webviews"], serde_json::json!(["main"]));
}

#[test]
fn only_the_capability_named_in_the_config_is_loaded() {
    let config = json("tauri.conf.json");
    let capability = json("capabilities/main.json");
    assert_eq!(
        config["app"]["security"]["capabilities"],
        serde_json::json!([capability["identifier"]])
    );
    let files = std::fs::read_dir(root().join("capabilities"))
        .unwrap()
        .count();
    assert_eq!(
        files, 1,
        "no capability file beside the one the config names"
    );
}

#[test]
fn the_window_loads_a_bundled_asset_and_no_dev_server() {
    let config = json("tauri.conf.json");
    assert!(config["build"].get("devUrl").is_none());
    assert!(config["build"].get("beforeDevCommand").is_none());
    assert_eq!(config["build"]["frontendDist"], "frontend");
    let windows = config["app"]["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0]["label"], "main");
    let url = windows[0]["url"].as_str().unwrap();
    assert_eq!(url, "index.html");
    assert!(root().join("frontend").join(url).is_file());
}

#[test]
fn the_csp_forbids_remote_script_and_any_connect_beyond_the_app() {
    assert_eq!(directive("default-src"), ["'self'"]);
    assert_eq!(directive("script-src"), ["'self'"]);
    let connect: BTreeSet<String> = directive("connect-src").into_iter().collect();
    let allowed: BTreeSet<String> = CONNECT_ALLOWED
        .iter()
        .map(|word| (*word).to_owned())
        .collect();
    assert!(connect.is_subset(&allowed), "{connect:?}");
    assert_eq!(directive("object-src"), ["'none'"]);
    assert_eq!(directive("frame-src"), ["'none'"]);
    assert_eq!(directive("base-uri"), ["'none'"]);
    for (name, words) in csp() {
        for word in words {
            assert!(!word.contains('*'), "{name} {word}");
            assert!(!word.contains("unsafe-eval"), "{name} {word}");
            assert!(
                !word.starts_with("ws:") && !word.starts_with("wss:"),
                "{name} {word}"
            );
            let remote = word.starts_with("http") && word != "http://ipc.localhost";
            assert!(!remote, "{name} {word}");
        }
    }
}

#[test]
fn the_shell_has_no_tauri_plugin_and_no_webview_socket_feature() {
    let manifest = std::fs::read_to_string(root().join("Cargo.toml")).unwrap();
    assert!(!manifest.contains("tauri-plugin"));
    let tauri_line = manifest
        .lines()
        .find(|line| line.starts_with("tauri = "))
        .expect("the shell depends on tauri");
    assert!(tauri_line.contains("=2.12.4"), "{tauri_line}");
    assert!(!tauri_line.contains("devtools"), "{tauri_line}");
}

#[test]
fn the_frontend_pulls_no_remote_script_and_ships_the_keys_help_bundle() {
    let page = std::fs::read_to_string(root().join("frontend/index.html")).unwrap();
    assert!(!page.contains("http://") && !page.contains("https://"));
    assert!(!page.contains("<script>"), "no inline script");
    let built = std::fs::read(root().join("frontend/keys-help.js")).unwrap();
    let source = std::fs::read(root().join("../../plugins/t3/keys-help/dist/plugin.js")).unwrap();
    assert_eq!(built, source, "the window ships the plugin's own bundle");
}
