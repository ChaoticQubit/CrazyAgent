//! The skills the owner's own Claude Code and Codex have, read from their home folder. A link
//! at the skills folder or at a skill is followed to the folder it leads to; none below it is.
//! A folder that is, holds or lies in a place the owner keeps keys or sign-ins in is refused,
//! but for the two skills folders themselves.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use kernel_sandbox::paths::{canonical, owner_secrets};
use rustix::fs::{Dir, FileType, Mode, fstat, openat};
use rustix::io::Errno;
use sdk::generated::folders::{FoundFolder, FoundFolders, LookedFolder};
use sha2::{Digest as _, Sha256};

use super::claims::Claim;
use super::walk::{HELD, held, kind, refusal};
use super::{Kept, out_of_bounds, shown};
use crate::key_files::CopyFor;
use crate::layout::HOST_ACCESS;

#[cfg(test)]
#[path = "found_tests.rs"]
mod tests;

/// Each tool the owner may have skills of and where it keeps them below the home folder.
const TOOLS: [(&str, &str); 2] = [("claude", ".claude/skills"), ("codex", ".codex/skills")];
const SKILLS: &str = "skills";

/// The most things a skills folder may hold, and the most of them one answer looks at.
const ENTRIES_MAX: usize = 1024;
const PART_FOLDERS: usize = 32;

/// The most bytes read of a skill's own file.
const HEAD_BYTES_MAX: usize = 8 * 1024;
const SKILL_FILE: &str = "SKILL.md";

fn real(path: &Path) -> Result<PathBuf, &'static str> {
    canonical(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => "folders_gone",
        _ => "folders_failed",
    })
}

/// Whether a folder's name is text the owner can read as it is, so its row names it as it is
/// called on the disk.
fn readable(name: &str) -> bool {
    shown(name) && ui::visible_text(name) == name
}

/// One entry of the disk, however its path is written.
type Identity = (u64, u64);

/// The entries a path passes through, its own first. Input: a path without links.
fn line(path: &Path) -> Vec<Option<Identity>> {
    let entry = |path: &Path| path.metadata().ok().map(|at| (at.dev(), at.ino()));
    path.ancestors().map(entry).collect()
}

/// Whether what one path passes through holds the entry another ends at.
fn lies_in(inner: &[Option<Identity>], outer: &[Option<Identity>]) -> bool {
    outer[0].is_some() && inner.contains(&outer[0])
}

/// A place no skill is copied from: one with the owner's keys or sign-ins, or the app's data.
struct Closed {
    path: PathBuf,
    line: Vec<Option<Identity>>,
    /// The skills folder in it, whose skills may be copied.
    skills: Option<Vec<Option<Identity>>>,
}

impl Closed {
    /// Every such place, each by its real path where it is there. Inputs: the owner's home and
    /// the app's state folder.
    fn all(home: &Path, state_root: &Path) -> Vec<Self> {
        let harnesses = (HOST_ACCESS.harness_folders)();
        let secrets = owner_secrets(home, &harnesses).map(|path| {
            let mut own = TOOLS.iter().map(|(_, below)| home.join(below));
            let open = own.any(|skills| skills.parent() == Some(&path));
            (path, open)
        });
        secrets
            .chain([(state_root.to_path_buf(), false)])
            .map(|(path, open)| {
                let path = canonical(&path).unwrap_or(path);
                let skills = path.join(SKILLS);
                let there = skills
                    .symlink_metadata()
                    .is_ok_and(|found| !found.is_symlink());
                Self {
                    line: line(&path),
                    skills: (open && there).then(|| line(&skills)),
                    path,
                }
            })
            .collect()
    }

    /// Whether a folder is, holds or lies in this place, its skills folder left aside. Inputs:
    /// the folder's real path and what it passes through.
    fn meets(&self, folder: &Path, through: &[Option<Identity>]) -> bool {
        let inside = folder.starts_with(&self.path) || lies_in(through, &self.line);
        let own = self.skills.as_ref();
        let around = self.path.starts_with(folder) || lies_in(&self.line, through);
        around || (inside && !own.is_some_and(|skills| lies_in(through, skills)))
    }
}

/// The header at the start of a skill's file, or all of its start when no header ends there.
/// Input: the file's first bytes. Output: the text, or `folders_hidden` when it is not text or
/// holds what its reader cannot see.
fn head(bytes: &[u8]) -> Result<String, &'static str> {
    let mut end = 0;
    let mut closed = false;
    for (at, line) in bytes.split_inclusive(|byte| *byte == b'\n').enumerate() {
        end += line.len();
        closed = at > 0 && line.starts_with(b"---");
        if closed {
            break;
        }
    }
    let text = match std::str::from_utf8(&bytes[..end]) {
        Ok(text) => text,
        Err(error) if !closed && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).map_err(|_| "folders_hidden")?
        }
        Err(_) => return Err("folders_hidden"),
    };
    match sdk::text::hides(text) {
        true => Err("folders_hidden"),
        false => Ok(text.to_owned()),
    }
}

/// Reads the start of a skill folder's own file. Input: the folder's real path. Output: its
/// header, or none for a folder without that file.
fn head_in(folder: &Path) -> Result<Option<String>, &'static str> {
    let folder = held(folder)?;
    let file = match openat(&folder, SKILL_FILE, HELD, Mode::empty()) {
        Ok(file) => file,
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(refusal(error)),
    };
    let stat = fstat(&file).map_err(refusal)?;
    if kind(&stat) != FileType::RegularFile {
        return Err("folders_special");
    }
    if stat.st_nlink != 1 {
        return Err("folders_link");
    }
    let mut bytes = Vec::new();
    std::fs::File::from(file)
        .take(HEAD_BYTES_MAX as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "folders_failed")?;
    head(&bytes).map(Some)
}

/// One tool's skills folder.
pub(super) struct Tool {
    /// The real path of the folder, none when the tool has none.
    root: Option<PathBuf>,
    /// Where the tool looks for the folder, whether links lead there or not.
    own: PathBuf,
    home: PathBuf,
    state_root: PathBuf,
    closed: Vec<Closed>,
}

impl Tool {
    /// A tool by its name. Inputs: the owner's home, the app's state folder and the name.
    ///
    /// # Errors
    ///
    /// `folders_unknown` for another tool, `folders_unsafe` for a skills folder that leads to
    /// the home folder, above it, to the app's data or to a place of keys, `folders_failed` for
    /// no known home or a folder that cannot be reached.
    pub(super) fn of(
        home: Option<&Path>,
        state_root: &Path,
        tool: &str,
    ) -> Result<Self, &'static str> {
        let (_, below) = TOOLS
            .iter()
            .find(|(name, _)| *name == tool)
            .ok_or("folders_unknown")?;
        let home = real(home.ok_or("folders_failed")?).map_err(|_| "folders_failed")?;
        let state_root = real(state_root).map_err(|_| "folders_failed")?;
        let own = home.join(below);
        let root = match real(&own) {
            Ok(root) => Some(root),
            Err("folders_gone") => None,
            Err(code) => return Err(code),
        };
        let tool = Self {
            root,
            own,
            closed: Closed::all(&home, &state_root),
            home,
            state_root,
        };
        match &tool.root {
            Some(root) if tool.refuses(root) => Err("folders_unsafe"),
            _ => Ok(tool),
        }
    }

    fn refuses(&self, folder: &Path) -> bool {
        let through = line(folder);
        out_of_bounds(folder, Some(&self.home), &self.state_root)
            || self
                .closed
                .iter()
                .any(|place| place.meets(folder, &through))
    }

    /// The names in the skills folder that may be a skill's, in order: folders and links whose
    /// names are not hidden.
    fn names(&self) -> Result<Vec<OsString>, &'static str> {
        let Some(root) = &self.root else {
            return Ok(Vec::new());
        };
        let folder = held(root).map_err(|_| "folders_failed")?;
        let mut names = Vec::new();
        for (at, entry) in Dir::read_from(&folder).map_err(refusal)?.enumerate() {
            let entry = entry.map_err(refusal)?;
            if at >= ENTRIES_MAX {
                return Err("folders_too_many");
            }
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            let plain = entry.file_type() == FileType::RegularFile;
            if !plain && !name.as_bytes().starts_with(b".") {
                names.push(name.to_owned());
            }
        }
        names.sort();
        Ok(names)
    }

    /// The real path of one skill, a link followed.
    fn skill(&self, name: &OsStr) -> Result<PathBuf, &'static str> {
        let root = self.root.as_deref().ok_or("folders_gone")?;
        let folder = real(&root.join(name))?;
        match self.refuses(&folder) {
            true => Err("folders_unsafe"),
            false => Ok(folder),
        }
    }

    /// What one name of the skills folder is. Output: the skill or why it cannot be read, none
    /// for what is no skill.
    fn found(&self, name: &OsStr) -> Option<FoundFolder> {
        let shown_name = name.to_str().filter(|name| readable(name));
        let place = self.skill(name);
        let same = place.as_ref().map_or(String::new(), |folder| {
            let digest = Sha256::digest(folder.as_os_str().as_bytes());
            digest.iter().map(|byte| format!("{byte:02x}")).collect()
        });
        let read = match place {
            Ok(folder) if !folder.is_dir() => return None,
            Ok(folder) => head_in(&folder).transpose()?,
            Err(code) => Err(code),
        };
        let read = shown_name.ok_or("folders_name").and(read);
        Some(FoundFolder {
            folder: ui::visible_text(&name.to_string_lossy()),
            same,
            problem: read.as_ref().err().map(|code| (*code).to_owned()),
            head: read.unwrap_or_default(),
        })
    }

    /// The skills from a place in the tool's folder on. Input: the place, 0 for the start.
    /// Output: each skill's folder name and header, and the place the next answer starts at.
    pub(super) fn list(&self, from: u32) -> Result<FoundFolders, &'static str> {
        let names = self.names()?;
        let from = usize::try_from(from).unwrap_or(usize::MAX).min(names.len());
        let end = names.len().min(from + PART_FOLDERS);
        Ok(FoundFolders {
            folders: names[from..end]
                .iter()
                .filter_map(|name| self.found(name))
                .collect(),
            next: (end < names.len())
                .then(|| u32::try_from(end).ok())
                .flatten(),
        })
    }

    /// The real path of the skill one plain folder name stands for.
    fn named(&self, folder: &str) -> Result<PathBuf, &'static str> {
        let mut parts = Path::new(folder).components();
        let one = matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(name)), None) if name == folder
        );
        if !one || folder.starts_with('.') || !readable(folder) {
            return Err("folders_unknown");
        }
        self.skill(OsStr::new(folder))
    }

    /// What a copy of one skill would hold and where the skill lies, copying nothing. Input:
    /// its folder's name. Output: the id [`Self::keep`] would give the copy, and the folder's
    /// real place, from `~` for one in the home folder, when a link leads there.
    ///
    /// # Errors
    ///
    /// As [`Self::keep`].
    pub(super) fn look(&self, folder: &str) -> Result<LookedFolder, &'static str> {
        let real = self.named(folder)?;
        let (tree, _) = super::wanted(&real, CopyFor::Packs, &|_| Ok(()))?;
        let linked = real != self.own.join(folder);
        Ok(LookedFolder {
            digest: tree.id(),
            place: linked.then(|| {
                let text = match real.strip_prefix(&self.home) {
                    Ok(below) => format!("~/{}", below.to_string_lossy()),
                    Err(_) => real.to_string_lossy().into_owned(),
                };
                ui::visible_text(&text)
            }),
        })
    }

    /// Keeps the app's own copy of one skill, as of a folder the owner picks. Input: its
    /// folder's name. Output: the copy, and the claim that holds it in the store.
    ///
    /// # Errors
    ///
    /// `folders_unknown` for a text that is not one plain folder name, `folders_gone` when
    /// nothing of that name is there, `folders_unsafe` for a link to the home folder, above it,
    /// to the app's data or to a place of keys, else what [`super::keep`] refuses.
    pub(super) fn keep(&self, folder: &str) -> Result<(Kept, Claim), &'static str> {
        super::keep_watched(
            &self.state_root,
            &self.named(folder)?,
            CopyFor::Packs,
            &|_| Ok(()),
        )
    }
}
