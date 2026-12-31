use super::ProjectSandbox;
use crate::paths::canonical;
use crate::profile::consts::SBPL_STRING_MAX;
use crate::profile::seatbelt::seatbelt_string;
use std::collections::BTreeSet;
use std::fs::{self, FileType};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The most folders one look reads or lists, the most hidden paths it finds in copies, the most
/// bytes of the folders' names it writes, and how deep one copy lies in another before the look
/// gives up.
const SEEN_MAX: usize = 4096;
const HOLDING_MAX: usize = 256;
const NAMED_BYTES_MAX: usize = 128 * 1024;
const DEPTH_MAX: usize = 6;

/// The folders of copies to deny the move of, by name, or that the look could not name them all.
pub(super) enum Held {
    Named(BTreeSet<String>),
    All,
}

struct Look<'a> {
    project: &'a Path,
    hidden: &'a [&'a str],
    containers: [PathBuf; 4],
    state: &'a str,
    seen: usize,
    holding: usize,
    bytes: usize,
    walked: BTreeSet<PathBuf>,
    named: BTreeSet<String>,
}

impl ProjectSandbox {
    /// Looks through the project's copies, and those in a writable root of the project, for
    /// each that has something at a hidden folder's path, following no link. Input: the hidden
    /// folders' paths from the project folder. Output: for each such copy every folder from
    /// below the project folder down to the hidden folder's parent, as Seatbelt strings in the
    /// disk's own letter case; `All` when the look is over its bounds, cannot read a folder or
    /// meets a name a profile cannot hold.
    pub(super) fn held_copies(&self, hidden: &[&str]) -> Held {
        let state = self.hooks.crazyagent_directory;
        let mut look = Look {
            project: &self.project_root,
            hidden,
            containers: [
                PathBuf::from("worktrees"),
                Path::new(state).join("worktrees"),
                Path::new(".claude").join("worktrees"),
                PathBuf::from(self.hooks.teammates_folder),
            ],
            state,
            seen: 0,
            holding: 0,
            bytes: 0,
            walked: BTreeSet::new(),
            named: BTreeSet::new(),
        };
        let roots = self
            .writable_roots()
            .filter(|root| root.starts_with(&self.project_root));
        let done = std::iter::once(&self.project_root)
            .chain(roots)
            .try_for_each(|root| look.copies_in(root, 0))
            .and_then(|()| look.landings());
        match done {
            Some(()) => Held::Named(look.named),
            None => Held::All,
        }
    }
}

impl Look<'_> {
    fn copies_in(&mut self, folder: &Path, depth: usize) -> Option<()> {
        if !self.walked.insert(folder.to_owned()) {
            return Some(());
        }
        for container in self.containers.clone() {
            let Some(container) = folder_at(folder, &container)? else {
                continue;
            };
            for copy in self.folders_in(&container)? {
                self.copy(&copy, depth + 1)?;
            }
        }
        Some(())
    }

    fn landings(&mut self) -> Option<()> {
        let Some(state) = folder_at(self.project, Path::new(self.state))? else {
            return Some(());
        };
        for folder in self.folders_in(&state)? {
            let name = folder.file_name()?.as_encoded_bytes();
            let prefix = b"landing-";
            if name.len() >= prefix.len() && name[..prefix.len()].eq_ignore_ascii_case(prefix) {
                self.copy(&folder, 1)?;
            }
        }
        Some(())
    }

    fn folders_in(&mut self, folder: &Path) -> Option<Vec<PathBuf>> {
        let mut folders = Vec::new();
        for entry in fs::read_dir(folder).ok()? {
            let entry = entry.ok()?;
            self.seen += 1;
            if self.seen > SEEN_MAX {
                return None;
            }
            if entry.file_type().ok()?.is_dir() {
                folders.push(entry.path());
            }
        }
        folders.sort();
        Some(folders)
    }

    fn copy(&mut self, copy: &Path, depth: usize) -> Option<()> {
        if depth > DEPTH_MAX {
            return None;
        }
        for relative in self.hidden {
            if kind_at(copy, Path::new(relative))?.is_some_and(|kind| !kind.is_symlink()) {
                self.name(&copy.join(relative))?;
            }
        }
        self.copies_in(copy, depth)
    }

    fn name(&mut self, hidden: &Path) -> Option<()> {
        self.holding += 1;
        if self.holding > HOLDING_MAX {
            return None;
        }
        let parent = canonical(hidden.parent()?).ok()?;
        if !parent.starts_with(self.project) {
            return None;
        }
        for folder in parent
            .ancestors()
            .take_while(|folder| *folder != self.project)
        {
            let name = written(folder)?;
            let length = name.len();
            if self.named.insert(name) {
                self.bytes += length;
            }
        }
        (self.bytes <= NAMED_BYTES_MAX).then_some(())
    }
}

/// What a path under a folder leads to when each part before the last is a folder and none is a
/// link. Inputs: the folder and the path from it. Output: the last part's kind, none when
/// nothing is there, or `None` when a part cannot be looked at.
fn kind_at(folder: &Path, relative: &Path) -> Option<Option<FileType>> {
    let mut path = folder.to_owned();
    let mut kind = None;
    for part in relative.components() {
        if kind.is_some_and(|kind: FileType| !kind.is_dir()) {
            return Some(None);
        }
        path.push(part);
        kind = match fs::symlink_metadata(&path) {
            Ok(found) => Some(found.file_type()),
            Err(error) => {
                return matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
                    .then_some(None);
            }
        };
    }
    Some(kind)
}

/// The path of a folder reached through folders only. Inputs: the folder it starts in and the
/// path from it. Output: the path, none when no such folder is there, or `None` when it cannot
/// be looked at.
fn folder_at(folder: &Path, relative: &Path) -> Option<Option<PathBuf>> {
    let kind = kind_at(folder, relative)?;
    Some(
        kind.is_some_and(|kind| kind.is_dir())
            .then(|| folder.join(relative)),
    )
}

/// A path as one Seatbelt string. Input: the path. Output: the string, or `None` when it is not
/// UTF-8, holds a control character a string has no escape for, or is longer than Seatbelt
/// reads.
fn written(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text
        .chars()
        .any(|character| character.is_control() && !matches!(character, '\n' | '\r' | '\t'))
    {
        return None;
    }
    Some(seatbelt_string(text)).filter(|string| string.len() - 2 <= SBPL_STRING_MAX)
}
