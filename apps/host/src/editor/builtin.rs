use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::{lock, plain};

#[cfg(test)]
mod tests;

/// The extension's folder in a project's extensions folder.
pub const FOLDER: &str = "crazyagent.crazyagent-ide-0.1.0";
const PROFILE: &str = "extensions.json";
const UNAVAILABLE: &str = "editor_extension_unavailable";

macro_rules! shipped_files {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_bytes!(concat!("../../../ide-extension/", $name)) as &[u8])),+]
    };
}

/// The extension as this host ships it: each file's path below its folder and its bytes.
const FILES: &[(&str, &[u8])] = shipped_files!(
    "package.json",
    "out/agents.js",
    "out/asked.js",
    "out/changes-view.js",
    "out/comments.js",
    "out/context.js",
    "out/extension.js",
    "out/git-forward.js",
    "out/git-index.js",
    "out/git-relay.js",
    "out/git-remote.js",
    "out/git-run.js",
    "out/panel.js",
    "out/pty.js",
    "out/read.js",
    "out/readonly.js",
    "out/reveal.js",
    "out/scm.js",
    "out/screen.js",
    "out/session.js",
    "out/sets.js",
    "out/settings.js",
    "out/shells.js",
    "out/sides.js",
    "out/terminal.js",
    "out/unsaved.js",
    "out/warning.js",
    "out/wire.js",
    "out/words.js",
    "themes/dark.json",
    "themes/light.json",
);

/// The list the server loads its extensions from, naming the built-in one and no other.
/// Without it the server removes the folder at its start.
fn profile(extensions: &Path) -> Option<Vec<u8>> {
    let (id, version) = lock::built_in()?;
    let location = extensions.join(FOLDER);
    let listed = json!([{
        "identifier": {"id": id},
        "version": version,
        "location": {"$mid": 1, "path": location.to_str()?, "scheme": "file"},
        "relativeLocation": FOLDER,
    }]);
    serde_json::to_vec(&listed).ok()
}

/// Makes a project's extensions folder hold the built-in extension as shipped and nothing
/// else, then reads it back. Input: the folder, private to this user, with no server running.
///
/// # Errors
///
/// `editor_extension_unavailable`, on which no server starts.
pub fn install(extensions: &Path) -> Result<(), &'static str> {
    write(extensions).map_err(|_| UNAVAILABLE)?;
    match shipped(extensions) {
        true => Ok(()),
        false => Err(UNAVAILABLE),
    }
}

fn write(extensions: &Path) -> io::Result<()> {
    for entry in fs::read_dir(extensions)? {
        let entry = entry?;
        match entry.file_type()?.is_dir() {
            true => fs::remove_dir_all(entry.path())?,
            false => fs::remove_file(entry.path())?,
        }
    }
    for (name, bytes) in FILES {
        let file = extensions.join(FOLDER).join(name);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(file, bytes)?;
    }
    let listed = profile(extensions).ok_or(io::ErrorKind::InvalidData)?;
    fs::write(extensions.join(PROFILE), listed)
}

/// Whether the folder holds exactly the shipped files and their list: no other file, folder
/// or link, and no changed byte. Input: a project's extensions folder.
pub fn shipped(extensions: &Path) -> bool {
    let Some(listed) = profile(extensions) else {
        return false;
    };
    let mut wanted: BTreeMap<PathBuf, &[u8]> = FILES
        .iter()
        .map(|(name, bytes)| (Path::new(FOLDER).join(name), *bytes))
        .collect();
    wanted.insert(PathBuf::from(PROFILE), &listed);
    only(extensions, Path::new(""), &mut wanted).unwrap_or(false) && wanted.is_empty()
}

/// Takes each file under `below` out of `wanted`. False at the first thing that is not there
/// with those bytes.
fn only(top: &Path, below: &Path, wanted: &mut BTreeMap<PathBuf, &[u8]>) -> io::Result<bool> {
    for entry in fs::read_dir(top.join(below))? {
        let entry = entry?;
        let found = below.join(entry.file_name());
        let kind = entry.file_type()?;
        let same = if kind.is_dir() {
            wanted.keys().any(|name| name.starts_with(&found)) && only(top, &found, wanted)?
        } else {
            match wanted.remove(&found) {
                Some(bytes) => {
                    kind.is_file() && plain(&top.join(&found), bytes.len() as u64)? == bytes
                }
                None => false,
            }
        };
        if !same {
            return Ok(false);
        }
    }
    Ok(true)
}
