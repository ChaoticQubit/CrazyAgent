use crate::access::AccessHooks;
use crate::paths::{Walked, canonical, harness_homes, owner_home, owner_secrets};
#[cfg(unix)]
use crate::profile::system_read_roots;
#[cfg(unix)]
use crate::tool_tree::{self, Unfit};
use std::path::{Path, PathBuf};

/// The most extra read-only folders one project may name.
pub const EXTRA_PATHS_MAX: usize = 8;

const PATH_TEXT_MAX: usize = 1024;

/// Checks one extra read-only folder the owner named for a project: an absolute existing
/// folder, taken in its canonical form, that neither holds the owner's home nor holds or
/// sits in a credential location, the CrazyAgent data folder or a harness home.
/// Inputs: the hooks, the typed path and the engine's data folder. Output: the canonical folder, or a
/// plain refusal code.
pub fn checked(hooks: &AccessHooks, text: &str, data_root: &Path) -> Result<PathBuf, &'static str> {
    checked_in(hooks, text, data_root, &mut None)
}

/// The owner home and the walks of its harness homes and secrets, taken once for every
/// folder one check or one list judges.
type OwnerWalks = Option<(PathBuf, Walked)>;

/// Checks one extra read-only folder as [`checked`] does, walking the owner home, its
/// harness homes and its secrets only when `walks` has none yet, then keeping them there,
/// and the folder itself once. Inputs: the hooks, the typed path, the engine's data folder
/// and the walks so far. Output: the canonical folder, or a plain refusal code.
fn checked_in(
    hooks: &AccessHooks,
    text: &str,
    data_root: &Path,
    walks: &mut OwnerWalks,
) -> Result<PathBuf, &'static str> {
    let typed = Path::new(text);
    if text.len() > PATH_TEXT_MAX || !typed.is_absolute() || text.chars().any(char::is_control) {
        return Err("read_path_not_absolute");
    }
    let real = canonical(typed).map_err(|_| "read_path_missing")?;
    if !real.is_dir() {
        return Err("read_path_not_folder");
    }
    let owner = match walks {
        Some((owner, _)) => owner.clone(),
        None => owner_home().map_err(|_| "read_path_owner_unknown")?,
    };
    if owner.starts_with(&real) {
        return Err("read_path_holds_home");
    }
    if walks.is_none() {
        let harnesses = (hooks.harness_folders)();
        let secrets: Vec<PathBuf> = owner_secrets(&owner, &harnesses).collect();
        let walked = Walked::of(&owner, &harness_homes(&owner, &harnesses), &secrets)
            .map_err(|_| "read_path_credentials")?;
        *walks = Some((owner, walked));
    }
    let (_, walked) = walks.as_mut().ok_or("read_path_credentials")?;
    let root = walked
        .walk_clear(&real)
        .map_err(|_| "read_path_credentials")?;
    let data = canonical(data_root).unwrap_or_else(|_| data_root.to_path_buf());
    if real.starts_with(&data) || data.starts_with(&real) {
        return Err("read_path_engine_data");
    }
    walked
        .grant_walked(&real, &root)
        .map_err(|_| "read_path_refused")?;
    Ok(real)
}

/// How a sandboxed agent on Linux reads an extra folder: whole, where the sandbox reads all around
/// it; file by file as it is at the agent's start, where it may be listed or, as it holds a place for
/// credentials, only its files opened by name; or not at all, as it holds more entries than are gone
/// through, folders too far down, or cannot be read.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxRead {
    Whole,
    Listed,
    Unlisted,
    TooMany,
    TooDeep,
    Unreadable,
}

/// How an agent of a project reads one extra folder on Linux, judged as its launch judges it
/// ([`crate::profile::ProjectSandbox::allow_extra_reads`]), which goes through the whole folder.
/// Inputs: the folder as [`checked`] gives it and the project's folder. Output: how it is read.
#[cfg(unix)]
pub fn linux_read(path: &Path, project: &Path) -> LinuxRead {
    let mut whole = system_read_roots().iter().map(Path::new).chain([project]);
    if whole.any(|root| path.starts_with(root)) {
        return LinuxRead::Whole;
    }
    match tool_tree::fits(path, &[project.to_path_buf()]) {
        Ok(true) => LinuxRead::Listed,
        Ok(false) => LinuxRead::Unlisted,
        Err(Unfit::Many(..)) => LinuxRead::TooMany,
        Err(Unfit::Deep(_)) => LinuxRead::TooDeep,
        Err(Unfit::Failed(_)) => LinuxRead::Unreadable,
    }
}

/// Checks a project's whole list of extra read-only folders as [`checked`] does, at most
/// [`EXTRA_PATHS_MAX`], dropping repeats. Inputs: the hooks, the typed paths and the
/// engine's data folder. Output: the canonical folders in order, or the first refusal code.
pub fn checked_all(
    hooks: &AccessHooks,
    texts: &[String],
    data_root: &Path,
) -> Result<Vec<PathBuf>, &'static str> {
    if texts.len() > EXTRA_PATHS_MAX {
        return Err("read_paths_too_many");
    }
    let mut paths: Vec<PathBuf> = Vec::with_capacity(texts.len());
    let mut walks = None;
    for text in texts {
        let path = checked_in(hooks, text, data_root, &mut walks)?;
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    assert!(paths.len() <= EXTRA_PATHS_MAX);
    Ok(paths)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_folder_on_linux_is_read_whole_listed_by_name_or_not_at_all() {
        let scratch = tempfile::tempdir().unwrap();
        let root = canonical(scratch.path()).unwrap();
        let project = root.join("project");
        let (plain, keys) = (root.join("plain"), root.join("keys"));
        let deep = (0..65).fold(root.join("deep"), |at, _| at.join("d"));
        for folder in [&project.join("docs"), &plain, &keys.join("lib/.ssh"), &deep] {
            fs::create_dir_all(folder).unwrap();
        }
        let read = |path: &Path| linux_read(path, &project);
        assert_eq!(read(Path::new("/usr/share")), LinuxRead::Whole);
        assert_eq!(read(&project.join("docs")), LinuxRead::Whole);
        assert_eq!(read(&plain), LinuxRead::Listed);
        assert_eq!(read(&root), LinuxRead::TooDeep);
        assert_eq!(read(&keys), LinuxRead::Unlisted);
        assert_eq!(read(&root.join("deep")), LinuxRead::TooDeep);
        assert_eq!(read(&root.join("gone")), LinuxRead::Unreadable);
    }
}
