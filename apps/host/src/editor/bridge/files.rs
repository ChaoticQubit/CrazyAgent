use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use kernel_common::names::CRAZYAGENT_DIRECTORY;
use sdk::generated::agents::Agent;
use serde::Deserialize;
use serde_json::{Value, json};

use super::asks::ANSWER_WAIT;
use super::{Served, locked, titled};

/// The most bytes of one path.
const PATH_BYTES_MAX: usize = 4096;

/// The refusal of a path that is not plain names below a folder.
const INVALID: &str = "editor_path_invalid";
/// The refusal of a path that a link leads out of its folder.
const OUTSIDE: &str = "editor_path_outside";
/// The refusal of a path where no file or folder is.
const MISSING: &str = "editor_path_missing";
/// The refusal of an agent the launch's project does not have, or that has no folder.
const UNKNOWN: &str = "ide_agent_unknown";

/// One file of an agent's worktree that the owner wants to change.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    agent: String,
    path: String,
}

/// Finds a file or folder below another folder, with every link followed. Inputs: the folder
/// and the path below it, empty for the folder itself. Output: the place, spelled below the
/// folder as given, and whether it is a folder.
///
/// # Errors
///
/// A fixed code for a path that is no plain relative path, leads out of the folder by a
/// link, or is neither a file nor a folder.
fn within(folder: &Path, path: &str) -> Result<(PathBuf, bool), &'static str> {
    let below = Path::new(path);
    let plain = below
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    if !plain || path.len() > PATH_BYTES_MAX || path.chars().any(char::is_control) {
        return Err(INVALID);
    }
    let real = |place: &Path| fs::canonicalize(place).map_err(|_| MISSING);
    let place = real(&folder.join(below))?;
    let inside = place
        .strip_prefix(real(folder)?)
        .map_err(|_| OUTSIDE)?
        .to_path_buf();
    let found = fs::symlink_metadata(&place).map_err(|_| MISSING)?;
    if !found.is_dir() && !found.is_file() {
        return Err(MISSING);
    }
    let named = match inside.as_os_str().is_empty() {
        true => folder.to_path_buf(),
        false => folder.join(inside),
    };
    Ok((named, found.is_dir()))
}

impl Served {
    /// An agent of this project with its worktree, which is a real folder at its own place and
    /// not a link.
    fn worktree(&self, id: &str) -> Result<(Agent, PathBuf), String> {
        let agent = self
            .agents
            .listed(&self.project)?
            .into_iter()
            .find(|one| one.id == id)
            .ok_or(UNKNOWN)?;
        let mut folder = self.root.clone();
        for part in [CRAZYAGENT_DIRECTORY, "worktrees", id] {
            let [Component::Normal(_)] = Path::new(part).components().collect::<Vec<_>>()[..]
            else {
                return Err(UNKNOWN.to_owned());
            };
            folder.push(part);
            if !fs::symlink_metadata(&folder).is_ok_and(|found| found.is_dir()) {
                return Err(UNKNOWN.to_owned());
            }
        }
        Ok((agent, folder))
    }

    /// Has the open editor show a file or folder of the project, or of one agent's worktree,
    /// and waits until it did. Inputs: the agent, none for the project, the path below that
    /// folder and the line to stand on, counted from 1. The editor is given the place with
    /// every link followed.
    ///
    /// # Errors
    ///
    /// A fixed code, on which nothing is shown later either.
    pub(crate) fn reveal(
        &self,
        agent: Option<&str>,
        path: &str,
        line: Option<u32>,
    ) -> Result<(), String> {
        if line == Some(0) {
            return Err(INVALID.to_owned());
        }
        let folder = match agent {
            None => self.root.clone(),
            Some(id) => self.worktree(id)?.1,
        };
        let (place, _) = within(&folder, path)?;
        let place = place.to_str().ok_or(INVALID)?;
        let mut what = json!({ "kind": "reveal", "path": place });
        if let Some(line) = line {
            what["line"] = line.into();
        }
        self.asks.put(what, ANSWER_WAIT).map_err(str::to_owned)
    }

    /// Says whether the owner may change a file of an agent's worktree, and whose it is, so
    /// the editor can ask first. Output: the agent's name and whether it is running.
    ///
    /// # Errors
    ///
    /// A fixed code for an agent of another project, a path that is not a file of its
    /// worktree, or a project whose agents' folders the editor may not write.
    pub(super) fn edit(&self, Edit { agent, path }: Edit) -> Result<Value, String> {
        if !locked(&self.lists).take(Instant::now()) {
            return Err("ide_lists_too_many".to_owned());
        }
        let (agent, folder) = self.worktree(&agent)?;
        let (_, is_folder) = within(&folder, &path)?;
        if is_folder {
            return Err(INVALID.to_owned());
        }
        if !self.agents.editable(&self.project)? {
            return Err("ide_agent_files_closed".to_owned());
        }
        Ok(json!({ "name": titled(&agent.task, &agent.id), "running": agent.state == "running" }))
    }
}
