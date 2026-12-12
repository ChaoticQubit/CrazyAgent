use std::path::Path;

const KEYS_HELP_BUNDLE: &str = "../../plugins/t3/keys-help/dist/plugin.js";
const COMMANDS: [&str; 1] = ["shell_status"];

fn main() {
    println!("cargo:rerun-if-changed={KEYS_HELP_BUNDLE}");
    println!("cargo:rerun-if-changed=capabilities");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    let bundle = Path::new(KEYS_HELP_BUNDLE);
    std::fs::copy(bundle, "frontend/keys-help.js").expect("the keys-help bundle is built");
    let manifest = tauri_build::AppManifest::new().commands(&COMMANDS);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("tauri build metadata");
}
