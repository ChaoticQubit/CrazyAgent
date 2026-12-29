use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use landing::diff::raw;

use super::super::SEQ;
use super::super::git::{FAILED, Git};

/// The failure of a landing that stopped part way and could not put the project back.
const LEFT_CHANGED: &str = "agents_project_left_changed";

/// What one path held.
enum Was {
    Nothing,
    Folder,
    Link(PathBuf),
    File(PathBuf),
}

/// What every path a switch of files writes or removes held before it, so a switch that
/// stops part way can be put back. The copies are under the project's git folder and are
/// removed with this value, unless putting back failed.
pub(super) struct Before {
    root: PathBuf,
    copies: PathBuf,
    paths: BTreeMap<PathBuf, Was>,
    absent_folders: BTreeSet<PathBuf>,
    keep: bool,
}

impl Before {
    /// Records the paths that differ between two trees as they are under `root` now.
    /// Inputs: the git, the folder and the two trees. Output: the record, or the failure,
    /// with nothing under the root changed.
    pub(super) fn take(
        git: &Git<'_>,
        root: &Path,
        from: &str,
        to: &str,
    ) -> Result<Self, &'static str> {
        let listed = git.changed(from, to, false)?;
        let copies = root.join(".git").join(format!(
            "crazyagent-before-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&copies).map_err(|_| FAILED)?;
        let mut before = Self {
            root: root.to_path_buf(),
            copies,
            paths: BTreeMap::new(),
            absent_folders: BTreeSet::new(),
            keep: false,
        };
        let mut names = Names::default();
        for (at, change) in raw(&listed)?.iter().enumerate() {
            let path = PathBuf::from(OsStr::from_bytes(change.path));
            for folder in path.ancestors().skip(1) {
                let full = root.join(folder);
                if !fs::symlink_metadata(full).is_ok_and(|found| found.is_dir()) {
                    before.absent_folders.insert(folder.to_path_buf());
                }
            }
            let was = before
                .read(&mut names, &path, at)
                .map_err(|_| "agents_your_files_in_the_way")?;
            before.paths.insert(path, was);
        }
        Ok(before)
    }

    /// What a path holds, a file's content copied aside as the copy numbered `at`.
    fn read(&self, names: &mut Names, path: &Path, at: usize) -> io::Result<Was> {
        let full = self.root.join(path);
        let Some(found) = names.exact(&full)? else {
            return Ok(Was::Nothing);
        };
        Ok(if found.is_dir() {
            Was::Folder
        } else if found.is_symlink() {
            Was::Link(fs::read_link(full)?)
        } else {
            let copy = self.copies.join(at.to_string());
            fs::copy(full, &copy)?;
            Was::File(copy)
        })
    }

    /// Whether a path holds what it held.
    fn same(&self, names: &mut Names, path: &Path, was: &Was) -> bool {
        let full = self.root.join(path);
        let Ok(found) = names.exact(&full) else {
            return false;
        };
        match (was, found) {
            (Was::Nothing, None) => true,
            (Was::Nothing, Some(found)) | (Was::Folder, Some(found)) => found.is_dir(),
            (Was::Link(target), Some(found)) => {
                found.is_symlink() && fs::read_link(full).is_ok_and(|have| have == *target)
            }
            (Was::File(copy), Some(found)) => {
                let kept = fs::metadata(copy);
                found.is_file()
                    && kept.is_ok_and(|kept| {
                        kept.len() == found.len()
                            && kept.permissions().mode() == found.permissions().mode()
                    })
                    && fs::read(copy).ok() == fs::read(full).ok()
            }
            (Was::Folder | Was::Link(_) | Was::File(_), None) => false,
        }
    }

    /// Puts every recorded path back as it was. Input: why the switch stopped. Output: that
    /// reason, or `agents_project_left_changed` when a path could not be put back, with the
    /// copies kept.
    pub(super) fn put_back(mut self, why: &'static str) -> &'static str {
        let mut names = Names::default();
        for (path, was) in self.paths.iter().rev() {
            if !self.same(&mut names, path, was) {
                let _ = fs::remove_file(self.root.join(path));
                names = Names::default();
            }
        }
        for folder in self.absent_folders.iter().rev() {
            let _ = fs::remove_dir(self.root.join(folder));
        }
        let mut names = Names::default();
        for (path, was) in &self.paths {
            if !self.same(&mut names, path, was) {
                let _ = self.write(path, was);
                names = Names::default();
            }
        }
        let mut names = Names::default();
        let whole = self
            .paths
            .iter()
            .all(|(path, was)| self.same(&mut names, path, was));
        if whole {
            return why;
        }
        self.keep = true;
        eprintln!("{LEFT_CHANGED} copies={}", self.copies.display());
        LEFT_CHANGED
    }

    fn write(&self, path: &Path, was: &Was) -> io::Result<()> {
        let full = self.root.join(path);
        if let Some(folder) = full.parent() {
            fs::create_dir_all(folder)?;
        }
        match was {
            Was::Nothing => Ok(()),
            Was::Folder => fs::create_dir_all(full),
            Was::Link(target) => symlink(target, full),
            Was::File(copy) => fs::copy(copy, full).map(drop),
        }
    }
}

impl Drop for Before {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.copies);
        }
    }
}

/// The names folders hold, read once each, so a name is matched by its exact letters on a
/// disk that takes two cases for one.
#[derive(Default)]
struct Names(BTreeMap<PathBuf, BTreeSet<OsString>>);

impl Names {
    /// The metadata of what stands at exactly this path, links not followed. Output: it,
    /// none when nothing has this name, or the failure to look.
    fn exact(&mut self, path: &Path) -> io::Result<Option<fs::Metadata>> {
        let found = match fs::symlink_metadata(path) {
            Ok(found) => found,
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Ok(Some(found));
        };
        if !self.0.contains_key(folder) {
            let held = fs::read_dir(folder)?
                .map(|entry| entry.map(|entry| entry.file_name()))
                .collect::<io::Result<BTreeSet<_>>>()?;
            self.0.insert(folder.to_path_buf(), held);
        }
        Ok(self.0[folder].contains(name).then_some(found))
    }
}
