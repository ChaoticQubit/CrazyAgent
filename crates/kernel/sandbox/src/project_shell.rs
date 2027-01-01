use crate::error::{SandboxError, invalid};
use crate::profile::ProjectSandbox;
use crate::profile::consts::{GIT_STATE_FILES, GIT_STATE_TREES, SHARED_INDEX, STORE_ALTERNATES};
use std::fs;
use std::path::{Path, PathBuf};

/// The names the host sets aside in a git folder begin so.
const ASIDE: &str = "crazyagent-";

/// The names of what the host keeps for the owner begin so, each with a folder [`KEPT`] in it whose
/// files are the owner's to take.
const ASIDE_KEPT: &str = "crazyagent-kept-";
const KEPT: &str = "kept";

/// The folder of the copies, in the project and in its state folder.
const WORKTREES: &str = "worktrees";

/// The most entries the state folder may have at its top for a shell to start, since each is named
/// to the call supervisor twice.
const STATE_ENTRIES_MAX: usize = 512;

/// What a project shell may not do in the project folder it writes whole, in the terms of the call
/// supervisor's held places: single names in `entries`, names with everything below them in `trees`,
/// a store no link and no folder is moved into, free names in a held tree in `openings`, every name
/// that begins as one in `begun` but below the names in `freed`, and in `fixed` and `fixed_in`
/// places that are written freely but stay where they are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ShellHolds {
    pub(crate) entries: Vec<PathBuf>,
    pub(crate) trees: Vec<PathBuf>,
    pub(crate) stores: Vec<PathBuf>,
    pub(crate) openings: Vec<PathBuf>,
    pub(crate) begun: Vec<PathBuf>,
    pub(crate) freed: Vec<PathBuf>,
    pub(crate) fixed: Vec<PathBuf>,
    pub(crate) fixed_in: Vec<PathBuf>,
}

/// Reads what the launch of a project shell holds, as the macOS boundary denies it
/// (`project_denies`, `git_link_denies`, `agent_admin_denies`, `submodule_denies` and
/// `ancestry_denies`), but for the top of the state folder, where nothing is made, moved or removed,
/// as in every other Linux launch in the project folder. A folder that is not there is held whole,
/// with what it would hold. Input: the policy. Output: the held places, or none for a policy that is
/// no project shell.
///
/// # Errors
///
/// When the state folder cannot be listed or has too many entries.
pub(crate) fn holds(sandbox: &ProjectSandbox) -> Result<Option<ShellHolds>, SandboxError> {
    if !sandbox.is_project_shell() {
        return Ok(None);
    }
    assert_eq!(sandbox.confinements(), 0);
    assert!(!sandbox.adds_worktrees() && !sandbox.writes_whole_root());
    let project = sandbox.project_root();
    let mut held = ShellHolds {
        entries: vec![project.to_path_buf()],
        trees: vec![project.join("context")],
        fixed_in: vec![project.join(WORKTREES)],
        ..ShellHolds::default()
    };
    git_folder(&project.join(".git"), &mut held);
    let state = project.join(kernel_common::names::CRAZYAGENT_DIRECTORY);
    state_folder(&state, &sandbox.protected_paths(), &mut held)?;
    let mut all = held.entries.iter().chain(&held.trees);
    assert!(all.all(|path| path.starts_with(project)));
    kept_are_held(
        &[project.to_path_buf()],
        sandbox.protected_paths().iter(),
        |path| held.holds(path),
    );
    Ok(Some(held))
}

/// Asserts that every kept path at or below a folder that is written whole is held. Inputs: the
/// folders, the kept paths and whether a path is held.
pub(crate) fn kept_are_held<'a>(
    written: &[PathBuf],
    mut kept: impl Iterator<Item = &'a PathBuf>,
    held: impl Fn(&Path) -> bool,
) {
    assert!(
        kept.all(|path| held(path) || !written.iter().any(|root| path.starts_with(root))),
        "a path kept from a folder that is written whole is held"
    );
}

impl ShellHolds {
    /// Whether a path is a held name or lies in a held tree no opening leads into.
    fn holds(&self, path: &Path) -> bool {
        let opened = |tree: &Path| {
            let mut openings = self.openings.iter();
            openings.any(|free| free.parent() == Some(tree) && path.starts_with(free))
        };
        self.entries.iter().any(|entry| entry == path)
            || self
                .trees
                .iter()
                .any(|tree| path.starts_with(tree) && !opened(tree))
    }
}

/// Adds what is held of the project's git folder. Inputs: the folder and the list.
fn git_folder(git: &Path, held: &mut ShellHolds) {
    if !plain_folder(git) {
        held.trees.push(git.to_path_buf());
        return;
    }
    held.entries.push(git.to_path_buf());
    held.entries
        .extend(GIT_STATE_FILES.map(|name| git.join(name)));
    held.entries.push(git.join("shallow"));
    held.trees
        .extend(GIT_STATE_TREES.map(|name| git.join(name)));
    held.trees
        .extend(["modules", "info", WORKTREES].map(|name| git.join(name)));
    held.stores.push(git.to_path_buf());
    held.begun
        .extend([SHARED_INDEX, ASIDE].map(|name| git.join(name)));
    held.freed.push(git.join(ASIDE_KEPT).join(KEPT));
    let objects = git.join("objects");
    let info = objects.join("info");
    if !plain_folder(&objects) {
        held.trees.push(objects);
    } else if !plain_folder(&info) {
        held.entries.push(objects);
        held.trees.push(info);
    } else {
        held.entries.push(objects);
        held.entries
            .extend(STORE_ALTERNATES.map(|name| info.join(name)));
        held.trees
            .extend(["commit-graph", "commit-graphs"].map(|name| info.join(name)));
        held.entries.push(info);
    }
}

/// Adds what is held of the folder of the app's own state: all of it but the plain entries there,
/// each of which is written with all below it and stays where it is. Inputs: the folder, the paths
/// every launch keeps and the list.
fn state_folder(
    state: &Path,
    protected: &[PathBuf],
    held: &mut ShellHolds,
) -> Result<(), SandboxError> {
    held.trees.push(state.to_path_buf());
    if !plain_folder(state) {
        return Ok(());
    }
    let kept = protected.iter().filter(|path| path.parent() == Some(state));
    held.trees.extend(kept.cloned());
    for entry in fs::read_dir(state)? {
        let entry = entry?;
        let (kind, path) = (entry.file_type()?, entry.path());
        if !(kind.is_dir() || kind.is_file()) || protected.contains(&path) {
            continue;
        }
        if held.openings.len() >= STATE_ENTRIES_MAX {
            return Err(invalid("the project's state folder has too many entries"));
        }
        if kind.is_dir() && entry.file_name() == WORKTREES {
            held.fixed_in.push(path.clone());
        } else {
            held.fixed.push(path.clone());
        }
        held.openings.push(path);
    }
    Ok(())
}

fn plain_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

#[cfg(test)]
mod tests;
