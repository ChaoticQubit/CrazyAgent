use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::{private, replace};

#[cfg(test)]
mod tests;

/// The built-in extension's manifest, for the one entry the allow list always holds.
const BUILT_IN: &str = include_str!("../../../ide-extension/package.json");

/// The file in a project's editor folder that lists every locked key with its value, for the
/// built-in extension to assert again in the owner's own settings.
pub const LOCKED_FILE: &str = "locked-settings.json";

/// The files one launch's lock wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// The server's machine settings, read above the owner's own.
    pub machine: PathBuf,
    /// The list of locked keys.
    pub locked: PathBuf,
}

/// The server's user data folder inside its data folder.
pub fn user_data(server_data: &Path) -> PathBuf {
    server_data.join("data")
}

/// The folder of the machine settings, which the server's sandbox may read and never write.
pub fn machine_folder(server_data: &Path) -> PathBuf {
    user_data(server_data).join("Machine")
}

/// The keys the workspace file carries, the layer above the machine settings for window
/// keys: AI, MCP and extension tools off, no AI search, recommendations or start page.
pub fn workspace_keys() -> Map<String, Value> {
    table([
        ("chat.disableAIFeatures", json!(true)),
        ("chat.mcp.access", json!("none")),
        ("chat.extensionTools.enabled", json!(false)),
        ("workbench.settings.showAISearchToggle", json!(false)),
        ("extensions.ignoreRecommendations", json!(true)),
        ("workbench.startupEditor", json!("none")),
    ])
}

/// Every locked key with its value: AI, agents, accounts of a marketplace, telemetry,
/// announcements, updates and automatic tasks off.
pub fn locked() -> Map<String, Value> {
    let mut all = table([
        ("chat.agent.enabled", json!(false)),
        ("chat.commandCenter.enabled", json!(false)),
        ("chat.mcp.gallery.enabled", json!(false)),
        ("window.commandCenter", json!(false)),
        ("terminal.integrated.initialHint", json!(false)),
        ("workbench.tips.enabled", json!(false)),
        ("workbench.welcomePage.extraAnnouncements", json!(false)),
        (
            "workbench.welcomePage.walkthroughs.openOnInstall",
            json!(false),
        ),
        (
            "workbench.remoteIndicator.showExtensionRecommendations",
            json!(false),
        ),
        ("search.searchView.semanticSearchBehavior", json!("manual")),
        ("telemetry.telemetryLevel", json!("off")),
        ("update.mode", json!("none")),
        ("extensions.autoUpdate", json!("off")),
        ("extensions.autoCheckUpdates", json!(false)),
        ("task.allowAutomaticTasks", json!("off")),
    ]);
    all.extend(workspace_keys());
    all
}

/// The settings the workbench page starts from before any settings file loads: the locked
/// keys, then the app's themes and a hidden second side bar, which the owner may change.
pub fn page_defaults() -> Map<String, Value> {
    let mut all = locked();
    all.extend(table([
        ("window.autoDetectColorScheme", json!(true)),
        (
            "workbench.preferredDarkColorTheme",
            json!("CrazyAgent Dark"),
        ),
        (
            "workbench.preferredLightColorTheme",
            json!("CrazyAgent Light"),
        ),
        (
            "workbench.secondarySideBar.defaultVisibility",
            json!("hidden"),
        ),
    ]));
    all
}

fn table<const N: usize>(pairs: [(&str, Value); N]) -> Map<String, Value> {
    pairs
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

/// The allow list: only the built-in extension at its own version, so nothing else installs
/// or runs.
fn allowed() -> Option<Value> {
    let manifest: Value = serde_json::from_str(BUILT_IN).ok()?;
    let id = format!(
        "{}.{}",
        manifest.get("publisher")?.as_str()?,
        manifest.get("name")?.as_str()?
    );
    let version = manifest.get("version")?.as_str()?;
    let mut allowed = Map::new();
    allowed.insert(id, json!([version]));
    Some(Value::Object(allowed))
}

/// Writes the lock before a server start: the machine settings, holding the locked keys and
/// the extension allow list and nothing an earlier server left, and the list of locked keys.
/// Inputs: the project's editor folder and the server data folder inside it, both private.
///
/// # Errors
///
/// `editor_settings_unwritable`, on which no server starts.
pub fn write(folder: &Path, server_data: &Path) -> Result<Written, &'static str> {
    const UNWRITABLE: &str = "editor_settings_unwritable";
    assert!(server_data.starts_with(folder) && server_data != folder);
    let machine = machine_folder(server_data);
    for path in [folder, server_data, &user_data(server_data), &machine] {
        private(path).map_err(|_| UNWRITABLE)?;
    }
    let mut settings = locked();
    settings.insert(
        "extensions.allowed".to_owned(),
        allowed().ok_or(UNWRITABLE)?,
    );
    let written = Written {
        machine: machine.join("settings.json"),
        locked: folder.join(LOCKED_FILE),
    };
    for (path, body) in [(&written.machine, settings), (&written.locked, locked())] {
        let text = serde_json::to_vec_pretty(&body).map_err(|_| UNWRITABLE)?;
        replace(folder, path, &text).map_err(|_| UNWRITABLE)?;
    }
    Ok(written)
}
