use std::fs;
use std::path::Path;

use crazyagent_plugin_harnesses::launch::Trust;

/// The name Codex reads a project's settings, hooks and exec rules from.
const SETTINGS: &str = ".codex";

/// How Codex is to treat the folders of a terminal launch in `working`, a copy of the
/// project folder `checkout`. It looks in `working` and each parent up to the first one
/// holding a `.git` that is no link, then in `checkout` and its parents the same way. A
/// folder has settings when any entry in it is named `.codex` in any letter case, or when
/// it cannot be listed. With no settings in any of them the working folder is trusted,
/// else every one of them is untrusted.
///
/// The answer holds for the moment of the look: an entry made afterwards is not seen
/// until the next launch.
///
/// # Errors
///
/// `agents_path_not_text` when a folder to record as untrusted is not text.
pub(super) fn terminal_trust(working: &Path, checkout: &Path) -> Result<Trust, &'static str> {
    let folders: Vec<&Path> = walk(working).into_iter().chain(walk(checkout)).collect();
    if !folders.iter().any(|folder| has_settings(folder)) {
        return Ok(Trust::Working);
    }
    folders
        .iter()
        .map(|folder| folder.to_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
        .map(Trust::Untrusted)
        .ok_or("agents_path_not_text")
}

/// `start` and each parent up to and including the first one holding a `.git` file or
/// folder, or up to the root. Input: an absolute folder. Output: the folders, nearest first.
fn walk(start: &Path) -> Vec<&Path> {
    let mut folders = Vec::new();
    for folder in start.ancestors() {
        folders.push(folder);
        if fs::symlink_metadata(folder.join(".git")).is_ok_and(|found| !found.is_symlink()) {
            break;
        }
    }
    folders
}

/// Whether a folder has an entry named [`SETTINGS`], or cannot be listed to the end.
/// Input: the folder. Output: the answer.
fn has_settings(folder: &Path) -> bool {
    fs::read_dir(folder).map_or(true, |mut entries| {
        entries.any(|entry| {
            entry.map_or(true, |entry| {
                entry.file_name().eq_ignore_ascii_case(SETTINGS)
            })
        })
    })
}

#[cfg(test)]
mod tests;
