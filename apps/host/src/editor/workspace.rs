use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::{lock, replace};

#[cfg(test)]
mod tests;

/// The workspace file in a project's editor folder, the only one its proxy opens.
pub const FILE: &str = "crazyagent.code-workspace";

/// The most agent folders the workspace lists.
pub const AGENTS_MAX: usize = 12;

const _: () = assert!(AGENTS_MAX >= crate::agents::RUNNING_MAX);

const NAME_CHARS_MAX: usize = 60;

/// One folder the workspace shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// The name the editor shows.
    pub name: String,
    /// The folder.
    pub path: PathBuf,
}

/// Writes the project's workspace file: the project, then its agents' worktrees, read only
/// until the owner unlocks a file, with the settings that hold over any folder's own. An
/// agent folder that is gone or lies outside the project's worktrees is left out. Inputs: the
/// project's editor folder, the project's canonical folder and the agents, those
/// that matter most first.
///
/// # Errors
///
/// `editor_workspace_unwritable`, on which no server starts.
pub fn write(folder: &Path, project: &Path, agents: &[Section]) -> Result<PathBuf, &'static str> {
    const UNWRITABLE: &str = "editor_workspace_unwritable";
    let worktrees = project
        .join(kernel_common::names::CRAZYAGENT_DIRECTORY)
        .join("worktrees");
    let text = |path: &Path| path.to_str().map(str::to_owned).ok_or(UNWRITABLE);
    let mut folders = vec![json!({ "name": "Project", "path": text(project)? })];
    let mut readonly = Map::new();
    let listed = agents
        .iter()
        .filter(|section| {
            section.path.parent() == Some(&worktrees)
                && std::fs::symlink_metadata(&section.path).is_ok_and(|found| found.is_dir())
        })
        .take(AGENTS_MAX);
    for section in listed {
        let path = text(&section.path)?;
        let name: String = section
            .name
            .chars()
            .filter(|one| !one.is_control())
            .take(NAME_CHARS_MAX)
            .collect();
        readonly.insert(format!("{path}/**"), Value::Bool(true));
        folders.push(json!({ "name": name, "path": path }));
    }
    let mut settings = lock::workspace_keys();
    settings.insert("git.detectSubmodules".to_owned(), Value::Bool(false));
    settings.insert("git.autoRepositoryDetection".to_owned(), Value::Bool(false));
    settings.insert("files.readonlyInclude".to_owned(), Value::Object(readonly));
    let body = json!({ "folders": folders, "settings": settings });
    let bytes = serde_json::to_vec_pretty(&body).map_err(|_| UNWRITABLE)?;
    let target = folder.join(FILE);
    replace(folder, &target, &bytes).map_err(|_| UNWRITABLE)?;
    Ok(target)
}
