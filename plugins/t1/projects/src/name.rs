//! The name a project is shown by, kept apart from the name of its folder.

use alloc::format;
use alloc::string::{String, ToString};
use sdk::Refusal;
use sdk::generated::storage;

use crate::commands::hidden;
use crate::edit::registered;
use crate::page::rejected;

/// The key prefix of every saved display name; the project id follows it.
const NAME: &str = "n/";

/// The most characters of a display name.
const CHARS_MAX: usize = 100;

fn valid(name: &str) -> bool {
    (1..=CHARS_MAX).contains(&name.chars().count()) && !name.chars().any(hidden)
}

/// Saves the name a registered project is shown by. Its folder and head record stay as they
/// are. Inputs: the plugin's host, the id and the name, which is trimmed. Output: unit,
/// `projects_name_invalid` for an empty, long or hidden-character name, the refusal of an
/// unknown id, or the bus refusal.
pub fn rename(host: &dyn sdk::Host, project: String, name: String) -> Result<(), Refusal> {
    registered(host, &project)?;
    let name = name.trim();
    if !valid(name) {
        return Err(rejected("projects_name_invalid"));
    }
    storage::put(host, format!("{NAME}{project}"), name.as_bytes().to_vec())
}

/// The name a project is shown by: the saved one, else its folder's. Inputs: the plugin's
/// host, the id and the folder name. Output: the name, or the bus refusal.
pub(crate) fn shown(host: &dyn sdk::Host, project: &str, folder: &str) -> Result<String, Refusal> {
    let saved = storage::get(host, format!("{NAME}{project}"))?
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|name| valid(name));
    Ok(saved.unwrap_or_else(|| folder.to_string()))
}

/// Drops a project's saved name. Inputs: the plugin's host and the id. Output: unit, or the
/// bus refusal.
pub(crate) fn forget(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    storage::remove(host, format!("{NAME}{project}")).map(drop)
}
