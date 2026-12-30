//! The skills Codex finds in a project by itself, switched off by their files, so an agent has
//! only those the owner turned on.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::Unapplied;
use crate::agents::briefed::{WORD_BYTES_MAX, toml_text};

/// Where Codex looks inside the folder it works in.
const PROJECT: [&str; 2] = [".agents/skills", ".codex/skills"];
/// Where it looks for the skills of everyone on this computer.
const MACHINE: &str = "/etc/codex/skills";
/// The most folders and names one start reads.
pub(super) const FOLDERS_MAX: usize = 2000;
const NAMES_MAX: usize = 50_000;

/// Finds every `SKILL.md` Codex could list for a project, by any link and at any depth, more
/// than it takes itself. Input: the folder the agent works in. Output: the `-c` setting that
/// switches them off, none when there are none, or the refusal when a folder cannot be read
/// to its end: a skill left unnamed would be given.
pub(super) fn switched_off(worktree: &Path) -> Result<Option<String>, Unapplied> {
    let mut found = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut names = NAMES_MAX;
    let mut open: Vec<PathBuf> = PROJECT.iter().map(|name| worktree.join(name)).collect();
    open.push(PathBuf::from(MACHINE));
    while let Some(folder) = open.pop() {
        let Some(folder) = there(folder.canonicalize())? else {
            continue;
        };
        if !folder.is_dir() || !seen.insert(folder.clone()) {
            continue;
        }
        if seen.len() > FOLDERS_MAX {
            return Err(Unapplied::ProjectSkills);
        }
        let Some(entries) = there(fs::read_dir(&folder))? else {
            continue;
        };
        for entry in entries {
            names = names.checked_sub(1).ok_or(Unapplied::ProjectSkills)?;
            let path = entry.map_err(|_| Unapplied::ProjectSkills)?.path();
            let is_skill = path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("SKILL.md"));
            if is_skill {
                let file = path.to_str().ok_or(Unapplied::ProjectSkills)?;
                found.insert(format!("{{path={},enabled=false}}", toml_text(file)));
            }
            if there(fs::metadata(&path))?.is_some_and(|found| found.is_dir()) {
                open.push(path);
            }
        }
    }
    let rules: Vec<String> = found.into_iter().collect();
    Ok((!rules.is_empty()).then(|| format!("skills.config=[{}]", rules.join(","))))
}

/// Adds [`switched_off`] to a Codex launch. Inputs: the folder the agent works in and the
/// launch words. Output: nothing, or why the launch is refused.
pub(in crate::agents) fn switch_off(
    worktree: &Path,
    words: &mut Vec<String>,
) -> Result<(), Unapplied> {
    let Some(setting) = switched_off(worktree)? else {
        return Ok(());
    };
    if setting.len() > WORD_BYTES_MAX {
        return Err(Unapplied::ProjectSkills);
    }
    let at = words
        .iter()
        .rposition(|word| word == "app-server")
        .ok_or(Unapplied::Unnamed)?;
    words.splice(at..at, ["-c".to_owned(), setting]);
    Ok(())
}

/// What a read found, none when nothing is at its path, or the refusal.
fn there<T>(read: io::Result<T>) -> Result<Option<T>, Unapplied> {
    match read {
        Ok(found) => Ok(Some(found)),
        Err(error) => match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Ok(None),
            _ => Err(Unapplied::ProjectSkills),
        },
    }
}
