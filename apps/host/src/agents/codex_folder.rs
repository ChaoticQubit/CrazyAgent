use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crazyagent_plugin_harnesses::launch::Trust;
use kernel_sandbox::paths::same_name;

/// The name Codex reads a project's settings, hooks and exec rules from.
pub(super) const SETTINGS: &str = ".codex";

/// How Codex is to treat the folders of a terminal launch in `working`, a copy of the
/// project folder `checkout`. It looks in `working` and each parent up to the first one
/// holding a `.git` that is no link, then in `checkout` and its parents the same way. A
/// folder has settings when the volume finds `.codex` in it, when any entry in it has that
/// name in any letter case, or when either cannot be told. With `holds`, no settings in any
/// of them and no `.codex` in the working folder's own path, the working folder is trusted,
/// else every one of them is untrusted.
///
/// The answer holds for the moment of the look. A trusted launch must run in a sandbox that
/// leaves [`SETTINGS`] unread, so `holds` says whether this launch can.
///
/// # Errors
///
/// `agents_path_not_text` when a folder to record as untrusted is not text.
pub(super) fn terminal_trust(
    working: &Path,
    checkout: &Path,
    holds: bool,
) -> Result<Trust, &'static str> {
    let folders: Vec<&Path> = walk(working).into_iter().chain(walk(checkout)).collect();
    let inside = working.components().any(|part| {
        part.as_os_str()
            .to_str()
            .is_some_and(|part| same_name(part, SETTINGS))
    });
    if holds && !inside && !folders.iter().any(|folder| has_settings(folder)) {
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
    let marked = |folder: &&Path| {
        fs::symlink_metadata(folder.join(".git")).is_ok_and(|entry| !entry.is_symlink())
    };
    let below = start
        .ancestors()
        .take_while(|folder| !marked(folder))
        .count();
    start.ancestors().take(below + 1).collect()
}

/// Whether a folder has an entry named [`SETTINGS`], or it cannot be told: looked up by the
/// name itself, as the volume compares it, and by listing to the end. Input: the folder.
/// Output: the answer.
fn has_settings(folder: &Path) -> bool {
    let absent = fs::symlink_metadata(folder.join(SETTINGS))
        .is_err_and(|error| error.kind() == ErrorKind::NotFound);
    if !absent {
        return true;
    }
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
