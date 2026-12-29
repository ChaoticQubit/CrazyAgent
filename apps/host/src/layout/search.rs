//! What program finding asks the host: where the owner's tools are installed below HOME and
//! which folders agents can write.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use crazyagent_plugin_projects::{HEADS_MAX, folder_name, head_id};
use kernel_common::names::ENGINE_DATABASE;
use kernel_storage::fs_home::{add, home, watch};
use rusqlite::Transaction;
use sdk::generated::storage::Provide as _;

use crate::sdk_storage::{HostLog, StorageCaps};

#[cfg(all(test, unix))]
mod tests;

/// The HOME folders installers put programs in, looked in after PATH.
const HOME_FOLDERS: [&str; 10] = [
    ".local/bin",
    ".npm-global/bin",
    ".bun/bin",
    ".cargo/bin",
    "bin",
    ".nvm/current/bin",
    ".local/share/fnm/aliases/default/bin",
    "Library/Application Support/fnm/aliases/default/bin",
    "Library/pnpm",
    ".local/share/pnpm",
];
/// The HOME folders only a harness installer of its own makes, Claude Code's local install.
pub(super) const HARNESS_FOLDERS: [&str; 1] = [".claude/local"];
/// Version managers' shim folders below HOME and the programs their shims link to. A shim
/// starts the real program by its own name, so it never runs as the program found.
const SHIM_FOLDERS: [&str; 3] = [".volta/bin", ".asdf/shims", ".local/share/mise/shims"];
const SHIM_PROGRAMS: [&str; 3] = ["volta-shim", "mise", "asdf"];
const PROJECTS: &str = "projects";
const NVM_ENTRIES_MAX: usize = 64;
const NVM_VERSIONS_MAX: usize = 8;
const NVM_ALIAS_BYTES_MAX: u64 = 64;
const PACKAGE_DEPTH_MAX: usize = 16;

/// A `/`-separated folder below HOME in this computer's spelling.
fn under(home: &Path, relative: &str) -> PathBuf {
    home.join(relative.split('/').collect::<PathBuf>())
}

/// The folders under HOME to look in: the usual user bin folders, then the `bin` of nvm's
/// installed Node versions. No shell runs. Input: HOME. Output: the folders, bounded.
pub(super) fn home_places(home: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = HOME_FOLDERS.iter().map(|one| under(home, one)).collect();
    folders.extend(nvm_folders(home));
    assert!(folders.len() <= HOME_FOLDERS.len() + NVM_VERSIONS_MAX);
    folders
}

/// The `bin` folders of nvm's Node versions, the default alias's first and then the newest.
/// Input: HOME. Output: at most [`NVM_VERSIONS_MAX`].
fn nvm_folders(home: &Path) -> Vec<PathBuf> {
    let versions = under(home, ".nvm/versions/node");
    let Ok(entries) = fs::read_dir(&versions) else {
        return Vec::new();
    };
    let mut found: Vec<(Vec<u64>, String)> = entries
        .take(NVM_ENTRIES_MAX)
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let numbers = numbers(name.strip_prefix('v')?)?;
            (numbers.len() == 3).then_some((numbers, name))
        })
        .collect();
    let alias = nvm_default(home).unwrap_or_default();
    found.sort_by(|one, other| {
        let preferred = |numbers: &[u64]| !alias.is_empty() && numbers.starts_with(&alias);
        let order = preferred(&other.0).cmp(&preferred(&one.0));
        order.then_with(|| other.0.cmp(&one.0))
    });
    found
        .into_iter()
        .take(NVM_VERSIONS_MAX)
        .map(|(_, name)| versions.join(name).join("bin"))
        .collect()
}

fn numbers(version: &str) -> Option<Vec<u64>> {
    version.split('.').map(|part| part.parse().ok()).collect()
}

/// The version nvm's default alias names, such as `22`; a named alias is not followed. Only a
/// regular file is read. Input: HOME. Output: the numbers, or none.
fn nvm_default(home: &Path) -> Option<Vec<u64>> {
    let file = under(home, ".nvm/alias/default");
    if !fs::symlink_metadata(&file).ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    let opened = fs::File::open(&file).ok()?;
    opened
        .take(NVM_ALIAS_BYTES_MAX)
        .read_to_string(&mut text)
        .ok()?;
    numbers(text.trim().trim_start_matches('v'))
}

/// Whether a file is a version manager's shim: in a shim folder below HOME as written or for
/// real, or really a shim program. Inputs: HOME and the file. Output: the answer.
pub(super) fn is_shim(home: Option<&Path>, path: &Path) -> bool {
    let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let runs_a_shim = real
        .file_name()
        .is_some_and(|name| SHIM_PROGRAMS.iter().any(|shim| name == *shim));
    let in_shims = |home: &Path| {
        SHIM_FOLDERS.iter().any(|relative| {
            let folder = under(home, relative);
            path.starts_with(&folder) || real.starts_with(&folder)
        })
    };
    runs_a_shim || home.is_some_and(in_shims)
}

/// The npm prefix a package's script sits in, whose own `node` runs it: the folder above
/// `lib/node_modules`. Input: the script's real file. Output: the prefix, or none.
pub(super) fn npm_prefix(script: &Path) -> Option<&Path> {
    let modules = script
        .ancestors()
        .take(PACKAGE_DEPTH_MAX)
        .find(|folder| folder.ends_with(Path::new("lib").join("node_modules")))?;
    modules.ancestors().nth(2)
}

/// Every folder of a project the host lists, which its agents can write, each as saved, with
/// its links resolved and in its one spelling. Input: the state root. Output: the folders,
/// none listed for a root with no store, or none at all when the list cannot be read whole.
pub(super) fn registered_projects(state_root: &Path) -> Option<Vec<PathBuf>> {
    match fs::symlink_metadata(state_root.join(ENGINE_DATABASE)) {
        Err(problem) if problem.kind() == ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
        Ok(_) => {}
    }
    let mut db = crate::store::reader(state_root).ok()?;
    let saved = listed(&db.transaction().ok()?)?;
    let mut folders = BTreeSet::new();
    for folder in saved {
        if !folder.is_absolute() {
            return None;
        }
        folders.extend(folder.canonicalize().ok());
        folders.extend(kernel_sandbox::paths::canonical(&folder).ok());
        folders.insert(folder);
    }
    Some(folders.into_iter().collect())
}

/// The keys of every project's head record. Input: the projects plugin's records. Output:
/// the keys, at most [`HEADS_MAX`], or none when they do not read whole.
fn head_keys(records: &StorageCaps<'_, '_, '_>) -> Option<Vec<String>> {
    let mut keys: Vec<String> = Vec::new();
    let mut after = "p/".to_owned();
    loop {
        let page = records.keys(PROJECTS, Some(after.clone())).ok()?;
        let listed = page.keys.len();
        let heads = page
            .keys
            .into_iter()
            .take_while(|key| key.starts_with("p/"));
        let before = keys.len();
        keys.extend(heads);
        if keys.len() > HEADS_MAX {
            return None;
        }
        if keys.len() - before < listed || !page.more {
            return Some(keys);
        }
        after = keys.last()?.clone();
    }
}

/// The folders the store names for projects, read in one transaction: where each listed
/// project is kept, and both ends of a move in flight. A folder that is gone stays named.
/// Input: the transaction. Output: the folders, or none for any part that does not read.
fn listed(tx: &Transaction<'_>) -> Option<Vec<PathBuf>> {
    let log = HostLog::reading(tx);
    let records = StorageCaps::new(&log, 0);
    let kept: HashMap<String, PathBuf> = add::recorded(tx).ok()?.into_iter().collect();
    let projects_home = home::home(tx).ok()?;
    let moving = home::pending(tx).ok()?;
    let mut folders = Vec::new();
    for key in head_keys(&records)? {
        let record = records.get(PROJECTS, key.clone()).ok()??;
        let name = folder_name(head_id(&key)?, &record).ok()?;
        if !watch::plain_name(&name) {
            return None;
        }
        match kept.get(&name) {
            Some(folder) => folders.push(folder.clone()),
            None => folders.extend(projects_home.iter().map(|home| home.join(&name))),
        }
        if let Some(moving) = &moving {
            folders.push(moving.origin.join(&name));
            folders.push(moving.target.join(&name));
        }
    }
    if let Some(moving) = home::project_pending(tx).ok()? {
        folders.extend([moving.origin, moving.target]);
    }
    Some(folders)
}
