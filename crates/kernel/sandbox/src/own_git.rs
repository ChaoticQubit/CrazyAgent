use crate::error::SandboxError;
use crate::profile::ProjectSandbox;
use crate::profile::consts::{ADMIN_LINKS, ADMIN_WRITES, GIT_STATE_FILES, GIT_STATE_TREES};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Where git keeps the repositories of submodules, in the project's git folder and in the one of
/// each worktree.
const MODULES: &str = "modules";

/// What the app's own git writes in a project's git folder on Linux: `folder` as one git folder
/// grant, less the single names in `entries` and the names in `trees` with everything below them,
/// which the call supervisor holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnGit {
    pub(crate) folder: PathBuf,
    pub(crate) entries: Vec<PathBuf>,
    pub(crate) trees: Vec<PathBuf>,
}

/// Reads what a policy's git writes in the project's git folder as one grant. Input: the policy.
/// Output: the grant and what is held in it; none for every policy but one built by
/// [`ProjectSandbox::adding_worktrees`], and where the project's `.git` is no plain folder.
///
/// # Errors
///
/// When the folder of the worktrees' git folders cannot be listed.
pub(crate) fn opened(sandbox: &ProjectSandbox) -> Result<Option<OwnGit>, SandboxError> {
    let git = sandbox.project_root().join(".git");
    if !sandbox.adds_worktrees() || sandbox.confinements() > 0 || !plain_folder(&git) {
        return Ok(None);
    }
    let mut entries: Vec<PathBuf> = GIT_STATE_FILES.map(|name| git.join(name)).into();
    entries.push(git.join("shallow"));
    let mut trees: Vec<PathBuf> = GIT_STATE_TREES.map(|name| git.join(name)).into();
    trees.extend([git.join(MODULES), git.join("info")]);
    let objects = git.join("objects");
    trees.push(if plain_folder(&objects) {
        objects.join("info")
    } else {
        objects
    });
    let worktrees = git.join("worktrees");
    match fs::symlink_metadata(&worktrees) {
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Ok(found) if found.is_dir() => {
            for entry in fs::read_dir(&worktrees)? {
                held_worktree(&entry?.path(), &mut entries, &mut trees);
            }
        }
        _ => trees.push(worktrees),
    }
    assert!(
        entries
            .iter()
            .chain(&trees)
            .all(|path| path != &git && path.starts_with(&git))
    );
    Ok(Some(OwnGit {
        folder: git,
        entries,
        trees,
    }))
}

/// Adds what is held of one worktree's git folder: the links that tie it to the project and to its
/// worktree, its own config and its submodules, or the whole name where it is no plain folder. Its
/// `HEAD` and index stay open. Inputs: the folder and the two lists.
fn held_worktree(admin: &Path, entries: &mut Vec<PathBuf>, trees: &mut Vec<PathBuf>) {
    if !plain_folder(admin) {
        trees.push(admin.to_path_buf());
        return;
    }
    let [_head, config] = ADMIN_WRITES;
    let [commondir, gitdir] = ADMIN_LINKS;
    entries.extend([commondir, gitdir, config].map(|name| admin.join(name)));
    trees.push(admin.join(MODULES));
}

fn plain_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

#[cfg(test)]
mod tests;
