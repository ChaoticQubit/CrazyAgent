use crate::error::SandboxError;
use crate::profile::ProjectSandbox;
use crate::profile::consts::{
    ADMIN_LINKS, ADMIN_STATE, ADMIN_WRITES, GIT_STATE_FILES, GIT_STATE_TREES, MULTI_PACK_INDEX,
    SHARED_INDEX,
};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Where git keeps the repositories of submodules, in the project's git folder and in the one of
/// each worktree.
const MODULES: &str = "modules";

/// What the app's own git writes in a project's git folder on Linux: `folder` as one git folder
/// grant, less the single names in `entries` and the names in `trees` with everything below them,
/// which the call supervisor holds, and `links`, the `.git` of each copy that is there, held with
/// everything below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OwnGit {
    pub(crate) folder: PathBuf,
    pub(crate) entries: Vec<PathBuf>,
    pub(crate) trees: Vec<PathBuf>,
    pub(crate) links: Vec<PathBuf>,
}

/// Reads what a policy's git writes in the project's git folder as one grant. Input: the policy.
/// Output: the grant and what is held in it; none for every policy but one built by
/// [`ProjectSandbox::adding_worktrees`], and where the project's `.git` is no plain folder.
///
/// # Errors
///
/// When the folder of the worktrees' git folders, or the one of the copies, cannot be listed.
pub(crate) fn opened(sandbox: &ProjectSandbox) -> Result<Option<OwnGit>, SandboxError> {
    let git = sandbox.project_root().join(".git");
    if !sandbox.adds_worktrees() || sandbox.confinements() > 0 || !plain_folder(&git) {
        return Ok(None);
    }
    let mut entries: Vec<PathBuf> = GIT_STATE_FILES.map(|name| git.join(name)).into();
    entries.push(git.join("shallow"));
    entries.extend(shared_indexes(&git)?);
    let mut trees: Vec<PathBuf> = GIT_STATE_TREES.map(|name| git.join(name)).into();
    trees.extend([git.join(MODULES), git.join("info")]);
    let objects = git.join("objects");
    trees.push(if plain_folder(&objects) {
        objects.join("info")
    } else {
        objects
    });
    let pack = git.join("objects/pack");
    if plain_folder(&pack) {
        entries.push(pack.join(MULTI_PACK_INDEX));
        trees.push(pack.join(format!("{MULTI_PACK_INDEX}.d")));
    }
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
        links: copies(sandbox.project_root())?,
    }))
}

/// The second files of the indexes in a git folder ([`SHARED_INDEX`]). One that is made later is
/// read by no index, since each names its own and none of those here can be changed. Input: the
/// folder. Output: the paths, or the error of the read.
pub(crate) fn shared_indexes(git: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(git)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(SHARED_INDEX.as_bytes()) {
            found.push(entry.path());
        }
    }
    Ok(found)
}

/// The `.git` of each copy in the project's worktrees folder, of which git makes one only for a
/// copy that is not there yet. Input: the project. Output: the paths, none where the folder is no
/// plain one.
fn copies(project: &Path) -> Result<Vec<PathBuf>, SandboxError> {
    let state = project.join(kernel_common::names::CRAZYAGENT_DIRECTORY);
    let folder = state.join("worktrees");
    if !plain_folder(&state) || !plain_folder(&folder) {
        return Ok(Vec::new());
    }
    let mut links = Vec::new();
    for entry in fs::read_dir(folder)? {
        let copy = entry?.path();
        let link = copy.join(".git");
        if plain_folder(&copy) && fs::symlink_metadata(&link).is_ok() {
            links.push(link);
        }
    }
    Ok(links)
}

/// Adds what is held of one worktree's git folder: the links that tie it to the project and to its
/// worktree, its own config, its submodules and a rebase or sequence half done, or the whole name
/// where it is no plain folder. Its `HEAD` and index stay open. Inputs: the folder and the two lists.
fn held_worktree(admin: &Path, entries: &mut Vec<PathBuf>, trees: &mut Vec<PathBuf>) {
    if !plain_folder(admin) {
        trees.push(admin.to_path_buf());
        return;
    }
    let [_head, config] = ADMIN_WRITES;
    let [commondir, gitdir] = ADMIN_LINKS;
    entries.extend([commondir, gitdir, config].map(|name| admin.join(name)));
    trees.push(admin.join(MODULES));
    trees.extend(ADMIN_STATE.map(|name| admin.join(name)));
}

fn plain_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

#[cfg(test)]
mod tests;
