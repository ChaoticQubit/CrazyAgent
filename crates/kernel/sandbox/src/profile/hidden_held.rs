use super::ProjectSandbox;
use crate::paths::{ascii_fold, canonical, same_name};
use crate::profile::consts::SBPL_STRING_MAX;
use crate::profile::seatbelt::seatbelt_string;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, FileType};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The most folders one look reads or lists, the most hidden paths it finds in copies, the most
/// bytes of the folders' names it writes, how deep one copy lies in another, and the most entries
/// it lists to match names before the look gives up.
const SEEN_MAX: usize = 4096;
const LISTED_MAX: usize = 1 << 18;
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
    listed: usize,
    listings: BTreeMap<PathBuf, Listing>,
}

/// The names in one folder with their kinds.
type Listing = Rc<[(OsString, FileType)]>;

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
            listed: 0,
            listings: BTreeMap::new(),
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
            for container in self.folders_at(folder, &container)? {
                for copy in self.folders_in(&container)? {
                    self.copy(&copy, depth + 1)?;
                }
            }
        }
        Some(())
    }

    fn landings(&mut self) -> Option<()> {
        for state in self.folders_at(self.project, Path::new(self.state))? {
            for folder in self.folders_in(&state)? {
                if starts_folded(&folder.file_name()?.to_string_lossy(), "landing-") {
                    self.copy(&folder, 1)?;
                }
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
            for (hidden, kind) in self.matching(copy, Path::new(relative))? {
                if !kind.is_symlink() {
                    self.name(&hidden)?;
                }
            }
        }
        self.copies_in(copy, depth)
    }

    fn folders_at(&mut self, folder: &Path, relative: &Path) -> Option<Vec<PathBuf>> {
        let found = self.matching(folder, relative)?;
        Some(
            found
                .into_iter()
                .filter_map(|(path, kind)| kind.is_dir().then_some(path))
                .collect(),
        )
    }

    /// What a path under a folder may lead to, each part matched by every name that folds onto it,
    /// as the profile's rules match it also where the disk does not, and each part before the last
    /// a folder and no link. Inputs: the folder and the path from it. Output: each path with its
    /// kind, or `None` when a folder cannot be listed or the look is over its bounds.
    fn matching(&mut self, folder: &Path, relative: &Path) -> Option<Vec<(PathBuf, FileType)>> {
        let mut folders = vec![folder.to_owned()];
        let mut found = Vec::new();
        let mut parts = relative.components().peekable();
        while let Some(part) = parts.next() {
            let mut matched = Vec::new();
            for folder in &folders {
                for (name, kind) in self.listing(folder)?.iter() {
                    if names(name, part.as_os_str()) {
                        matched.push((folder.join(name), *kind));
                    }
                }
            }
            if parts.peek().is_none() {
                found = matched;
                break;
            }
            folders = matched
                .into_iter()
                .filter_map(|(path, kind)| kind.is_dir().then_some(path))
                .collect();
        }
        Some(found)
    }

    fn listing(&mut self, folder: &Path) -> Option<Listing> {
        if let Some(listing) = self.listings.get(folder) {
            return Some(listing.clone());
        }
        let mut listing = Vec::new();
        match fs::read_dir(folder) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry.ok()?;
                    self.listed += 1;
                    if self.listed > LISTED_MAX {
                        return None;
                    }
                    listing.push((entry.file_name(), entry.file_type().ok()?));
                }
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(_) => return None,
        }
        listing.sort_by(|one, other| one.0.cmp(&other.0));
        let listing = Listing::from(listing);
        self.listings.insert(folder.to_owned(), listing.clone());
        Some(listing)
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

/// Whether a name on the disk may be the one a part of a path names. Inputs: the two. Output:
/// the answer of [`same_name`], or of equality for one that is not UTF-8.
fn names(entry: &OsStr, part: &OsStr) -> bool {
    match (entry.to_str(), part.to_str()) {
        (Some(entry), Some(part)) => same_name(entry, part),
        _ => entry == part,
    }
}

/// Whether a name starts with a lower case ASCII prefix in any spelling that folds onto it.
/// Inputs: the name and the prefix. Output: the answer.
fn starts_folded(name: &str, prefix: &str) -> bool {
    let mut folded = String::new();
    for point in name.chars() {
        if folded.len() >= prefix.len() {
            break;
        }
        match ascii_fold(point.encode_utf8(&mut [0; 4])) {
            Some(ascii) => folded.push_str(&ascii),
            None => return false,
        }
    }
    folded.starts_with(prefix)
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::net::SandboxNetwork;
    use crate::test_hooks::STAND_IN;

    #[test]
    fn a_name_is_matched_in_every_spelling_that_folds_onto_it() {
        for (entry, part) in [
            ("WORKTREES", "worktrees"),
            ("pr\u{131}vate", "private"),
            ("Wor\u{212a}trees", "worktrees"),
        ] {
            assert!(names(OsStr::new(entry), OsStr::new(part)), "{entry}");
        }
        assert!(!names(OsStr::new("private-notes"), OsStr::new("private")));
        for (name, starts) in [
            ("LAND\u{131}NG-one", true),
            ("landing-", true),
            ("landing", false),
            ("l\u{e9}nding-one", false),
        ] {
            assert_eq!(starts_folded(name, "landing-"), starts, "{name}");
        }
    }

    #[test]
    fn a_copy_under_any_spelling_the_rules_take_is_held() {
        let state = STAND_IN.crazyagent_directory;
        for (copy, hidden) in [
            (".claude/WORKTREES/one".to_owned(), "private"),
            (".claude/worktrees/one".to_owned(), "pr\u{131}vate"),
            (format!("{state}/land\u{131}ng-one"), "private"),
        ] {
            let scratch = tempfile::tempdir().unwrap();
            let root = canonical(scratch.path()).unwrap();
            let [project, home, tmp] = ["project", "home", "tmp"].map(|name| root.join(name));
            for folder in [&home, &tmp, &project.join(&copy).join(hidden)] {
                fs::create_dir_all(folder).unwrap();
            }
            let network = SandboxNetwork::Open;
            let sandbox = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network).unwrap();
            let Held::Named(named) = sandbox.held_copies(&["private"]) else {
                panic!("{copy}/{hidden}: not named");
            };
            let held = written(&project.join(&copy)).unwrap();
            assert!(named.contains(&held), "{copy}/{hidden}: {named:?}");
        }
    }
}
