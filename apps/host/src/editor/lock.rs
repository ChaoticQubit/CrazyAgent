use std::path::{Path, PathBuf};

use kernel_sandbox::ide_shell::owner_shell;
use kernel_sandbox::policy::AgentAccess;
use serde_json::{Map, Value, json};

use super::{git_shim, private, replace};

#[cfg(test)]
mod tests;

/// The built-in extension's manifest, for the one entry the allow list always holds.
const BUILT_IN: &str = include_str!("../../../ide-extension/package.json");

/// The file in a project's editor folder that lists every locked key with its value, for the
/// built-in extension to assert again in the owner's own settings.
pub const LOCKED_FILE: &str = "locked-settings.json";

/// The shells the editor finds by itself, each of which would open in its own server.
const DETECTED: [&str; 6] = ["bash", "zsh", "fish", "tmux", "pwsh", "sh"];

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
/// keys: AI, MCP and extension tools off, no AI search, recommendations or start page, and
/// diffs that show changes of white space.
pub fn workspace_keys() -> Map<String, Value> {
    keys(json!({
        "chat.disableAIFeatures": true,
        "chat.mcp.access": "none",
        "chat.extensionTools.enabled": false,
        "workbench.settings.showAISearchToggle": false,
        "extensions.ignoreRecommendations": true,
        "workbench.startupEditor": "none",
        "diffEditor.ignoreTrimWhitespace": false,
    }))
}

/// Every locked key with its value: AI, agents, accounts of a marketplace, telemetry,
/// announcements, updates and automatic tasks off, a shell of the server ended with the window
/// that shows it, and a question before a link of a page leaves for the browser.
pub fn locked() -> Map<String, Value> {
    let below_the_workspace = keys(json!({
        "chat.agent.enabled": false,
        "chat.commandCenter.enabled": false,
        "chat.mcp.gallery.enabled": false,
        "window.commandCenter": false,
        "terminal.integrated.initialHint": false,
        "terminal.integrated.enablePersistentSessions": false,
        "workbench.tips.enabled": false,
        "workbench.welcomePage.extraAnnouncements": false,
        "workbench.welcomePage.walkthroughs.openOnInstall": false,
        "workbench.remoteIndicator.showExtensionRecommendations": false,
        "search.searchView.semanticSearchBehavior": "manual",
        "telemetry.telemetryLevel": "off",
        "update.mode": "none",
        "extensions.autoUpdate": "off",
        "extensions.autoCheckUpdates": false,
        "task.allowAutomaticTasks": "off",
        "workbench.trustedDomains.promptInTrustedWorkspace": true,
    }));
    workspace_keys()
        .into_iter()
        .chain(below_the_workspace)
        .collect()
}

/// The settings of the terminals: only the built-in extension's profiles, which the host opens
/// and confines, are offered, a new terminal opens at the project's level, and a task runs in
/// the owner's shell inside the server's own sandbox. Input: the project's level.
fn terminals(access: AgentAccess) -> Map<String, Value> {
    let default = match access {
        AgentAccess::Sandboxed => "Sandboxed",
        AgentAccess::OwnBranch => "Own branch",
        AgentAccess::Full => "Full access",
    };
    let hidden: Map<String, Value> = DETECTED
        .iter()
        .map(|name| ((*name).to_owned(), Value::Null))
        .collect();
    let shell = owner_shell().unwrap_or_else(|_| PathBuf::from("/bin/sh"));
    let os = if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    };
    let key = |name: &str| format!("terminal.integrated.{name}.{os}");
    Map::from_iter([
        (key("profiles"), Value::Object(hidden)),
        (key("defaultProfile"), json!(default)),
        (
            key("automationProfile"),
            json!({ "path": shell, "args": ["-l"] }),
        ),
    ])
}

/// The settings the workbench page starts from before any settings file loads: the locked
/// keys, then the app's themes and a hidden second side bar, which the owner may change.
pub fn page_defaults() -> Map<String, Value> {
    let look = keys(json!({
        "window.autoDetectColorScheme": true,
        "workbench.preferredDarkColorTheme": "CrazyAgent Dark",
        "workbench.preferredLightColorTheme": "CrazyAgent Light",
        "workbench.secondarySideBar.defaultVisibility": "hidden",
    }));
    locked().into_iter().chain(look).collect()
}

/// The members of a settings table written out as an object.
fn keys(table: Value) -> Map<String, Value> {
    match table {
        Value::Object(keys) => keys,
        _ => unreachable!("a settings table is an object"),
    }
}

/// The built-in extension's id and version, from its manifest.
pub(super) fn built_in() -> Option<(String, String)> {
    let manifest: Value = serde_json::from_str(BUILT_IN).ok()?;
    let part = |name: &str| manifest.get(name)?.as_str();
    let id = format!("{}.{}", part("publisher")?, part("name")?);
    Some((id, part("version")?.to_owned()))
}

/// The allow list: only the built-in extension at its own version, so nothing else installs
/// or runs.
fn allowed() -> Option<Value> {
    let (id, version) = built_in()?;
    let mut allowed = Map::new();
    allowed.insert(id, json!([version]));
    Some(Value::Object(allowed))
}

/// Writes the lock before a server start: the machine settings, holding the locked keys and
/// the extension allow list and nothing an earlier server left, and the list of locked keys.
/// Inputs: the project's editor folder and the server data folder inside it, both private, the
/// project's level and the git a server below Full access runs through the host's program.
///
/// # Errors
///
/// `editor_settings_unwritable` or `editor_git_unwritable`, on which no server starts.
pub fn write(
    folder: &Path,
    server_data: &Path,
    access: AgentAccess,
    git: Option<&Path>,
) -> Result<Written, &'static str> {
    const UNWRITABLE: &str = "editor_settings_unwritable";
    assert!(server_data.starts_with(folder) && server_data != folder);
    let machine = machine_folder(server_data);
    for path in [folder, server_data, &user_data(server_data), &machine] {
        private(path).map_err(|_| UNWRITABLE)?;
    }
    let mut settings = locked();
    settings.extend(terminals(access));
    settings.insert(
        "extensions.allowed".to_owned(),
        allowed().ok_or(UNWRITABLE)?,
    );
    if let Some(git) = git.filter(|_| access != AgentAccess::Full) {
        let shim = git_shim::write(folder, &machine, git)?;
        settings.extend(git_shim::settings(&shim));
    }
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
