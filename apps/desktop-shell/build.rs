use std::path::Path;

const PLUGINS_DIR: &str = "../../plugins/t3";
const BUNDLES_OUT: &str = "frontend/plugins";
const COMMANDS: [&str; 23] = [
    "shell_status",
    "engine_start",
    "host_call",
    "session_close",
    "session_feed",
    "owner_answer",
    "owner_choose",
    "terminal_open",
    "terminal_plan",
    "terminal_place",
    "terminal_ask",
    "terminal_close",
    "terminal_list",
    "terminal_menu",
    "terminal_fonts",
    "terminal_style",
    "terminal_input",
    "terminal_send",
    "window_theme",
    "editor_ask",
    "editor_open",
    "editor_place",
    "editor_leave",
];

/// Whether a folder name is a bundle name: 1 to 64 of a-z, 0-9 and `-`, the names the plugin
/// worker accepts.
fn is_bundle_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// The index module the plugin worker checks a name against, one line listing every bundle.
fn index_module(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().map(|name| format!("\"{name}\"")).collect();
    format!("export const PLUGINS = [{}];\n", quoted.join(", "))
}

/// Copies every built t3 plugin bundle into `frontend/plugins/<name>.js` and writes
/// `frontend/plugins/index.js` naming them, so a new screen needs no build line.
fn copy_bundles() {
    let out = Path::new(BUNDLES_OUT);
    if out.exists() {
        std::fs::remove_dir_all(out).expect("the generated bundle folder is replaced");
    }
    std::fs::create_dir_all(out).expect("the bundle folder is created");
    let mut names: Vec<String> = std::fs::read_dir(PLUGINS_DIR)
        .expect("the t3 plugin folder is readable")
        .map(|entry| entry.expect("a t3 entry is readable"))
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert!(
        !names.is_empty(),
        "at least one t3 plugin is bundled, the shell draws keys-help"
    );
    for name in &names {
        assert!(is_bundle_name(name), "{name} is not a bundle name");
        let bundle = Path::new(PLUGINS_DIR).join(name).join("dist/plugin.js");
        println!("cargo:rerun-if-changed={}", bundle.display());
        std::fs::copy(&bundle, out.join(format!("{name}.js")))
            .unwrap_or_else(|error| panic!("the {name} bundle is built: {error}"));
    }
    std::fs::write(out.join("index.js"), index_module(&names))
        .expect("the bundle index is written");
}

fn main() {
    println!("cargo:rerun-if-changed={PLUGINS_DIR}");
    println!("cargo:rerun-if-changed=capabilities");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    copy_bundles();
    let manifest = tauri_build::AppManifest::new().commands(&COMMANDS);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("tauri build metadata");
}
