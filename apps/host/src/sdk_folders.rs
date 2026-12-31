//! The app's own copies of picked folders, under the state folder, which no sandboxed agent
//! can open. A copy is named by the SHA-256 of its content, written whole or not at all, and
//! read only while it still has that content.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use sdk::Refusal;
use sdk::generated::folders::{
    FilePart, FolderFile, FoundFolders, KeptFolder, LookedFolder, Provide,
};
use sdk::generated::storage;
use sha2::{Digest as _, Sha256};

use crate::key_files::{CopyFor, marks_a_key};

use claims::{Claim, Part};

pub(crate) mod claims;
#[cfg(unix)]
mod found;
#[cfg(test)]
#[cfg(unix)]
mod tests;

/// The folder under the state folder that holds the copies.
pub(crate) const STORE: &str = "plugin-folders";

/// The bounds of one kept folder.
const FILES_MAX: usize = 200;
const BYTES_MAX: usize = 8 * 1024 * 1024;
const DEPTH_MAX: usize = 8;
const ENTRIES_MAX: usize = 2 * FILES_MAX;

/// The most bytes of a file one read answers.
const PART_BYTES: usize = 32 * 1024;

/// The two folders at a picked folder's top that a copy keeps although their names are hidden.
const MANIFEST_FOLDERS: [&str; 2] = [".claude-plugin", ".codex-plugin"];

/// The most paths an answer names that are not in a copy.
pub(crate) const LEFT_OUT_NAMED: usize = 32;

/// How long one call goes on starting copies of the owner's skills, well inside the time its
/// caller waits for the answer.
pub(crate) const COPYING: Duration = Duration::from_secs(5);

/// How long a copy nothing names stays, so that a page still open on it can add it.
const UNNAMED_FOR: Duration = Duration::from_secs(24 * 3600);

/// The most copies one sweep deletes, so that the call behind it answers in time.
const SWEPT_MAX: usize = 64;

/// The start of the name of a copy that is not yet, or no longer, a kept folder.
const PARTIAL: &str = ".partial-";

/// A point of a copy, where a test makes the disk or the picked folder change.
#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) enum Step<'a> {
    Listed(&'a str),
    Opened(&'a str),
    Writing(&'a str),
    Recording,
}

type Watch<'a> = &'a dyn Fn(Step<'_>) -> io::Result<()>;

/// A folder or a file of a copy, by its path below the root with `/` between names.
pub(crate) struct Entry {
    pub(crate) path: String,
    pub(crate) file: Option<File>,
}

/// A file's bytes and whether its owner may run it.
pub(crate) struct File {
    pub(crate) runs: bool,
    pub(crate) data: Vec<u8>,
}

/// A whole folder in memory, its entries in path order.
pub(crate) struct Tree(Vec<Entry>);

/// What a walk may still take.
struct Left<'a> {
    files: usize,
    bytes: usize,
    entries: usize,
    skipped: &'a dyn Fn(&str) -> bool,
    /// The paths `skipped` named, in the order they were met.
    left_out: Vec<String>,
}

impl<'a> Left<'a> {
    fn new(skipped: &'a dyn Fn(&str) -> bool) -> Self {
        Self {
            files: FILES_MAX,
            bytes: BYTES_MAX,
            entries: ENTRIES_MAX,
            skipped,
            left_out: Vec::new(),
        }
    }
}

impl Tree {
    /// Reads a folder whole. Input: its real path. Output: its content.
    ///
    /// # Errors
    ///
    /// A `folders_*` code for a link, a second name of a file, a device or a pipe, an entry
    /// swapped or changed while it was read, a name that hides characters, a folder over the
    /// bounds or one that cannot be read.
    pub(crate) fn read(root: &Path) -> Result<Self, &'static str> {
        Self::read_watched(root, &|_| Ok(()))
    }

    fn read_watched(root: &Path, watch: Watch<'_>) -> Result<Self, &'static str> {
        Ok(Self::read_without(root, &|_| false, watch)?.0)
    }

    /// Reads a folder but for the paths `skipped` names, which are never opened. Output: its
    /// content and those paths.
    fn read_without(
        root: &Path,
        skipped: &dyn Fn(&str) -> bool,
        watch: Watch<'_>,
    ) -> Result<(Self, Vec<String>), &'static str> {
        let mut entries = Vec::new();
        let mut left = Left::new(skipped);
        walk::read(root, &mut left, &mut entries, watch)?;
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok((Self(entries), left.left_out))
    }

    /// The content without the folders no file is in.
    fn without_empty(mut self) -> Self {
        let held: BTreeSet<String> = self
            .0
            .iter()
            .filter(|entry| entry.file.is_some())
            .flat_map(|entry| {
                entry
                    .path
                    .match_indices('/')
                    .map(|(at, _)| &entry.path[..at])
            })
            .map(str::to_owned)
            .collect();
        self.0
            .retain(|entry| entry.file.is_some() || held.contains(&entry.path));
        self
    }

    /// The digest that names this content: each entry's kind, path and bytes, each length
    /// written before its bytes. Output: 64 lowercase hex digits.
    pub(crate) fn id(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(b"crazyagent-folder-1\0");
        for entry in &self.0 {
            let kind = match &entry.file {
                None => b"d",
                Some(file) if file.runs => b"x",
                Some(_) => b"f",
            };
            hash.update(kind);
            hash.update((entry.path.len() as u64).to_le_bytes());
            hash.update(entry.path.as_bytes());
            if let Some(file) = &entry.file {
                hash.update((file.data.len() as u64).to_le_bytes());
                hash.update(&file.data);
            }
        }
        hash.finalize().iter().fold(String::new(), |mut id, byte| {
            id.push_str(&format!("{byte:02x}"));
            id
        })
    }

    pub(crate) fn entries(&self) -> &[Entry] {
        &self.0
    }

    /// Writes the content into a new folder, owner-only, and flushes it to the disk. Inputs:
    /// the folder to make and the modes of a file that runs and of one that does not.
    fn write(&self, into: &Path, watch: Watch<'_>) -> io::Result<()> {
        make_folder(into)?;
        let mut folders = vec![into.to_path_buf()];
        for entry in &self.0 {
            let target = into.join(&entry.path);
            let Some(file) = &entry.file else {
                make_folder(&target)?;
                folders.push(target);
                continue;
            };
            watch(Step::Writing(&entry.path))?;
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(
                &mut options,
                if file.runs { 0o500 } else { 0o400 },
            );
            let mut made = options.open(&target)?;
            made.write_all(&file.data)?;
            made.sync_all()?;
        }
        folders.iter().rev().try_for_each(|folder| flush(folder))
    }
}

/// Makes one folder only this user can open, failing where one is there already.
pub(crate) fn make_folder(folder: &Path) -> io::Result<()> {
    crate::layout::private_dirs().create(folder)
}

/// Puts a folder's list of names on the disk, which only Unix lets a program ask for.
fn flush(folder: &Path) -> io::Result<()> {
    match cfg!(unix) {
        true => fs::File::open(folder)?.sync_all(),
        false => Ok(()),
    }
}

/// Whether a text is a copy's id, never a path.
fn is_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether a folder is none a copy may be made of: a file system root, the owner's home folder
/// or above it, or one that holds or lies in the app's data. Inputs: the folder, the owner's
/// home when known and the app's data, each by its real path.
pub(crate) fn out_of_bounds(folder: &Path, owner: Option<&Path>, data: &Path) -> bool {
    folder.parent().is_none()
        || owner.is_some_and(|owner| owner.starts_with(folder))
        || folder.starts_with(data)
        || data.starts_with(folder)
}

/// Whether a name is one the owner can read as it is.
fn shown(name: &str) -> bool {
    !name.chars().any(char::is_control) && !sdk::text::hides(name)
}

/// Whether a picked folder's entry stays out of the app's copy: a hidden one but a manifest
/// folder, or one whose name marks a key or a password in a folder copied for that.
fn left_out(path: &str, copied: CopyFor) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.starts_with('.') {
        true => !MANIFEST_FOLDERS.contains(&path),
        false => marks_a_key(name, copied),
    }
}

/// The kept copy an id names, read whole and checked against the id.
///
/// # Errors
///
/// `folders_unknown` for a text that is no id or names no copy, `folders_changed` for a copy
/// whose content no longer has that digest, else what [`Tree::read`] refuses.
pub(crate) fn stored(state_root: &Path, id: &str) -> Result<Tree, &'static str> {
    if !is_id(id) {
        return Err("folders_unknown");
    }
    let root = state_root
        .canonicalize()
        .map_err(|_| "folders_unknown")?
        .join(STORE)
        .join(id);
    if !fs::symlink_metadata(&root).is_ok_and(|found| found.is_dir()) {
        return Err("folders_unknown");
    }
    let tree = Tree::read(&root)?;
    match tree.id() == id {
        true => Ok(tree),
        false => Err("folders_changed"),
    }
}

/// A copy the app keeps: its id, the same for the same content, and the picked folder's paths
/// that are not in it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Kept {
    pub(crate) id: String,
    pub(crate) left_out: Vec<String>,
}

/// What a copy of a folder holds, without what stays out of it. Inputs: the folder's real path
/// and what it is copied for. Output: the content and the paths left out.
fn wanted(
    picked: &Path,
    copied: CopyFor,
    watch: Watch<'_>,
) -> Result<(Tree, Vec<String>), &'static str> {
    let (tree, left_out) = Tree::read_without(picked, &|path| left_out(path, copied), watch)?;
    let tree = tree.without_empty();
    match (tree.0.is_empty(), left_out.is_empty()) {
        (true, true) => Err("folders_empty"),
        (true, false) => Err("folders_left_out"),
        (false, _) => Ok((tree, left_out)),
    }
}

/// Keeps the app's own copy of a folder, but for hidden files, those named like a key and
/// folders with nothing left in them. Inputs: the state folder, the picked folder by its real
/// path and what it is copied for. Output: the copy, which no sweep takes for one nothing wants while this host runs.
///
/// # Errors
///
/// What [`Tree::read`] refuses, `folders_empty` for a folder with no file, `folders_left_out`
/// for one whose every file is hidden or named like a key,
/// `folders_unsupported` where no link-free copy can be made and `folders_failed` for a copy
/// that cannot be written, which leaves nothing behind.
pub(crate) fn keep(
    state_root: &Path,
    picked: &Path,
    copied: CopyFor,
) -> Result<Kept, &'static str> {
    let (kept, claim) = keep_watched(state_root, picked, copied, &|_| Ok(()))?;
    claim.picked();
    Ok(kept)
}

/// The folder of the copies by its real path, made when it is not there.
fn store_in(state_root: &Path) -> io::Result<PathBuf> {
    let store = state_root.canonicalize()?.join(STORE);
    match make_folder(&store) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    match fs::symlink_metadata(&store)?.is_dir() {
        true => Ok(store),
        false => Err(io::ErrorKind::NotADirectory.into()),
    }
}

/// Keeps a copy as [`keep`] does. Output: the copy, and the claim that holds it in the store.
fn keep_watched(
    state_root: &Path,
    picked: &Path,
    copied: CopyFor,
    watch: Watch<'_>,
) -> Result<(Kept, Claim), &'static str> {
    if !cfg!(unix) {
        return Err("folders_unsupported");
    }
    let (tree, left_out) = wanted(picked, copied, watch)?;
    let id = tree.id();
    let failed = |_: io::Error| "folders_failed";
    let store = store_in(state_root).map_err(failed)?;
    claims::clear(&store).map_err(failed)?;
    let claim = Claim::of(store.join(&id));
    if stored(state_root, &id).is_ok() {
        let _ = fs::File::open(claim.copy()).and_then(|copy| copy.set_modified(SystemTime::now()));
    } else {
        let part = Part::new(&store);
        record(&tree, state_root, part, &id, claim.copy(), watch).map_err(failed)?;
        flush(&store).map_err(failed)?;
    }
    Ok((Kept { id, left_out }, claim))
}

/// The plugin whose records name the copies its skills and hooks use.
const PACKS: &str = "packs";

/// Throws away a copy that no skill or hook uses, once a pick of it is over. Inputs: the
/// state root, the storage and the copy's id. Output: nothing, or the storage's refusal. A
/// copy a running import needs and one that cannot be removed stay.
pub(crate) fn drop_unused(
    state_root: &Path,
    storage: &dyn storage::Provide,
    id: &str,
) -> Result<(), Refusal> {
    if !is_id(id) {
        return Ok(());
    }
    let mut after = None;
    loop {
        let page = storage.keys(PACKS, after)?;
        for key in &page.keys {
            let record = storage.get(PACKS, key.clone())?.unwrap_or_default();
            if record.windows(id.len()).any(|part| part == id.as_bytes()) {
                return Ok(());
            }
        }
        after = page.keys.last().cloned();
        if !page.more || after.is_none() {
            break;
        }
    }
    let _ = delete_copy(state_root, id);
    Ok(())
}

fn delete_copy(state_root: &Path, id: &str) -> io::Result<()> {
    let store = state_root.canonicalize()?.join(STORE);
    let Some(part) = claims::take_out(&store.join(id), 0)? else {
        return Ok(());
    };
    flush(&store)?;
    part.delete()
}

/// Writes the copy aside, reads it back and only then gives it its id's name. A copy that
/// cannot be written leaves nothing behind.
fn record(
    tree: &Tree,
    state_root: &Path,
    part: Part,
    id: &str,
    copy: &Path,
    watch: Watch<'_>,
) -> io::Result<()> {
    let written = tree.write(part.path(), watch).and_then(|()| {
        let written = Tree::read(part.path());
        match written.is_ok_and(|written| written.id() == id) {
            true => watch(Step::Recording),
            false => Err(io::ErrorKind::InvalidData.into()),
        }
    });
    if let Err(error) = written {
        let _ = part.delete();
        return Err(error);
    }
    claims::publish(part, copy, || stored(state_root, id).is_ok())
}

/// The copies nothing touched for as long as [`UNNAMED_FOR`]. Input: the state folder. Output:
/// their paths, none when the store cannot be read.
pub(crate) fn untouched(state_root: &Path) -> Vec<PathBuf> {
    let Ok(root) = state_root.canonicalize() else {
        return Vec::new();
    };
    let copies = fs::read_dir(root.join(STORE)).into_iter().flatten();
    copies
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let touched = entry.metadata().ok()?.modified().ok()?;
            let old = touched.elapsed().is_ok_and(|age| age >= UNNAMED_FOR);
            (old && is_id(entry.file_name().to_str()?)).then(|| entry.path())
        })
        .collect()
}

/// Takes copies out of the store, but for those with these ids and those a pick or an import of
/// this host holds. Inputs: the copies and the ids. Output: them, for the caller to delete.
pub(crate) fn take_out_unnamed(copies: Vec<PathBuf>, held: &BTreeSet<String>) -> Vec<Part> {
    let named = |copy: &Path| {
        let id = copy.file_name().and_then(|name| name.to_str());
        id.is_none_or(|id| held.contains(id))
    };
    copies
        .iter()
        .filter(|copy| !named(copy))
        .filter_map(|copy| claims::take_out_unpicked(copy).ok().flatten())
        .take(SWEPT_MAX)
        .collect()
}

fn refused(code: &'static str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

/// The `folders` calls over one state folder. No agent's launch depends on what they remove:
/// each agent has copies of its own.
pub(crate) struct FolderCaps<'a> {
    pub(crate) state_root: &'a Path,
    /// The owner's home folder, whose skills are looked for only while this is set.
    pub(crate) owner_home: Option<&'a Path>,
    /// When this call stops starting copies.
    pub(crate) until: Instant,
    /// The copies this call made or found, held in the store until it ends.
    claimed: Mutex<Vec<Claim>>,
}

impl<'a> FolderCaps<'a> {
    /// The calls of one plugin's call. Inputs: the state folder, the owner's home folder when
    /// known and when the call stops starting copies.
    pub(crate) fn new(state_root: &'a Path, owner_home: Option<&'a Path>, until: Instant) -> Self {
        Self {
            state_root,
            owner_home,
            until,
            claimed: Mutex::new(Vec::new()),
        }
    }

    fn claimed(&self) -> MutexGuard<'_, Vec<Claim>> {
        self.claimed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the copies this call made or found out of the store, but for those with these ids
    /// and those another running import needs. Output: them, for the caller to delete.
    pub(crate) fn take_out_but(&self, held: &BTreeSet<String>) -> Vec<Part> {
        let claimed = std::mem::take(&mut *self.claimed());
        let mut copies: BTreeMap<&Path, usize> = BTreeMap::new();
        for claim in &claimed {
            *copies.entry(claim.copy()).or_default() += 1;
        }
        let named = |copy: &Path| {
            let id = copy.file_name().and_then(|name| name.to_str());
            id.is_none_or(|id| held.contains(id))
        };
        copies
            .into_iter()
            .filter(|(copy, _)| !named(copy))
            .filter_map(|(copy, own)| claims::take_out(copy, own).ok().flatten())
            .collect()
    }

    /// Takes a copy out of the store, but for one another running import needs. Input: its id.
    /// Output: whether it is gone.
    fn take_out(&self, id: &str) -> io::Result<bool> {
        let store = self.state_root.canonicalize()?.join(STORE);
        let copy = store.join(id);
        let mut claimed = self.claimed();
        let own = claimed.iter().filter(|claim| claim.copy() == copy).count();
        let Some(part) = claims::take_out(&copy, own)? else {
            return Ok(false);
        };
        claimed.retain(|claim| claim.copy() != copy);
        flush(&store)?;
        part.delete()?;
        Ok(true)
    }
}

impl Provide for FolderCaps<'_> {
    fn files(&self, _: &'static str, id: String) -> Result<Vec<FolderFile>, Refusal> {
        let tree = stored(self.state_root, &id).map_err(refused)?;
        Ok(tree
            .entries()
            .iter()
            .filter_map(|entry| {
                entry.file.as_ref().map(|file| FolderFile {
                    path: entry.path.clone(),
                    bytes: file.data.len() as u64,
                    runs: file.runs,
                })
            })
            .collect())
    }

    fn read(
        &self,
        _: &'static str,
        id: String,
        path: String,
        from: u64,
    ) -> Result<FilePart, Refusal> {
        let tree = stored(self.state_root, &id).map_err(refused)?;
        let file = tree
            .entries()
            .iter()
            .find(|entry| entry.path == path)
            .and_then(|entry| entry.file.as_ref())
            .ok_or_else(|| refused("folders_unknown"))?;
        let from = usize::try_from(from)
            .unwrap_or(usize::MAX)
            .min(file.data.len());
        let end = file.data.len().min(from + PART_BYTES);
        Ok(FilePart {
            data: file.data[from..end].to_vec(),
            more: end < file.data.len(),
        })
    }

    fn found(&self, _: &'static str, tool: String, from: u32) -> Result<FoundFolders, Refusal> {
        #[cfg(unix)]
        return found::Tool::of(self.owner_home, self.state_root, &tool)
            .and_then(|tool| tool.list(from))
            .map_err(refused);
        #[cfg(not(unix))]
        {
            let _ = (self.owner_home, tool, from);
            Err(refused("folders_unsupported"))
        }
    }

    fn look_found(
        &self,
        _: &'static str,
        tool: String,
        folder: String,
    ) -> Result<LookedFolder, Refusal> {
        if Instant::now() >= self.until {
            return Err(refused("folders_later"));
        }
        #[cfg(unix)]
        return found::Tool::of(self.owner_home, self.state_root, &tool)
            .and_then(|tool| tool.look(&folder))
            .map_err(refused);
        #[cfg(not(unix))]
        {
            let _ = (tool, folder);
            Err(refused("folders_unsupported"))
        }
    }

    fn drop(&self, _: &'static str, id: String) -> Result<bool, Refusal> {
        if !is_id(&id) {
            return Err(refused("folders_unknown"));
        }
        match self.take_out(&id) {
            Ok(gone) => Ok(gone),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(_) => Err(refused("folders_failed")),
        }
    }

    fn shipped(&self, _: &'static str, _: String) -> Result<String, Refusal> {
        Err(crate::security_caps::absent())
    }

    fn keep_found(
        &self,
        _: &'static str,
        tool: String,
        folder: String,
    ) -> Result<KeptFolder, Refusal> {
        if Instant::now() >= self.until {
            return Err(refused("folders_later"));
        }
        #[cfg(unix)]
        {
            let (kept, claim) = found::Tool::of(self.owner_home, self.state_root, &tool)
                .and_then(|tool| tool.keep(&folder))
                .map_err(refused)?;
            self.claimed().push(claim);
            Ok(KeptFolder {
                id: kept.id,
                left_out_count: u32::try_from(kept.left_out.len()).unwrap_or(u32::MAX),
                left_out: kept.left_out.into_iter().take(LEFT_OUT_NAMED).collect(),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = (tool, folder);
            Err(refused("folders_unsupported"))
        }
    }
}

#[cfg(unix)]
mod walk {
    use std::io::{self, Read as _};
    use std::os::fd::OwnedFd;
    use std::path::{Component, Path};

    use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, open, openat, statat};
    use rustix::io::Errno;

    use super::{DEPTH_MAX, Entry, File, Left, Step, Watch, shown};

    /// Open without following a link and without waiting for the far end of a pipe.
    pub(super) const HELD: OFlags = OFlags::RDONLY
        .union(OFlags::NOFOLLOW)
        .union(OFlags::NONBLOCK)
        .union(OFlags::CLOEXEC);

    pub(super) fn refusal(error: Errno) -> &'static str {
        match error {
            Errno::LOOP | Errno::NOTDIR => "folders_link",
            _ => "folders_failed",
        }
    }

    pub(super) fn read(
        root: &Path,
        left: &mut Left,
        into: &mut Vec<Entry>,
        watch: Watch<'_>,
    ) -> Result<(), &'static str> {
        let folder = held(root)?;
        walk(&folder, "", DEPTH_MAX, left, into, watch)
    }

    /// Opens a real path one name at a time, so no part of it can be a link.
    pub(super) fn held(root: &Path) -> Result<OwnedFd, &'static str> {
        let flags = OFlags::DIRECTORY | HELD;
        let top = open("/", flags, Mode::empty()).map_err(refusal)?;
        root.components()
            .try_fold(top, |above, component| match component {
                Component::Normal(name) => {
                    openat(&above, name, flags, Mode::empty()).map_err(refusal)
                }
                Component::RootDir => Ok(above),
                _ => Err("folders_link"),
            })
    }

    /// The names in a held folder, in order, within what is left of the entries.
    fn names(folder: &OwnedFd, left: &mut Left) -> Result<Vec<String>, &'static str> {
        let mut listed = Vec::new();
        for entry in Dir::read_from(folder).map_err(refusal)? {
            let entry = entry.map_err(refusal)?;
            let raw = entry.file_name();
            if ![c".", c".."].contains(&raw) {
                listed.push(name_within(raw, left)?);
            }
        }
        listed.sort();
        Ok(listed)
    }

    /// One listed name as text, counted against the entries left; a name that is not text
    /// or hides characters is refused.
    fn name_within(raw: &std::ffi::CStr, left: &mut Left) -> Result<String, &'static str> {
        let Some(remaining) = left.entries.checked_sub(1) else {
            return Err("folders_too_large");
        };
        left.entries = remaining;
        match raw.to_str() {
            Ok(text) if shown(text) => Ok(text.into()),
            _ => Err("folders_name"),
        }
    }

    pub(super) fn kind(stat: &Stat) -> FileType {
        FileType::from_raw_mode(stat.st_mode)
    }

    fn walk(
        folder: &OwnedFd,
        below: &str,
        depth: usize,
        left: &mut Left,
        into: &mut Vec<Entry>,
        watch: Watch<'_>,
    ) -> Result<(), &'static str> {
        let failed = |_: io::Error| "folders_failed";
        for name in names(folder, left)? {
            let path = format!("{below}{name}");
            let listed =
                statat(folder, name.as_str(), AtFlags::SYMLINK_NOFOLLOW).map_err(refusal)?;
            match kind(&listed) {
                FileType::Directory | FileType::RegularFile => {}
                FileType::Symlink => return Err("folders_link"),
                _ => return Err("folders_special"),
            }
            if (left.skipped)(&path) {
                left.left_out.push(path);
                continue;
            }
            watch(Step::Listed(&path)).map_err(failed)?;
            let opened = openat(folder, name.as_str(), HELD, Mode::empty()).map_err(refusal)?;
            let before = fstat(&opened).map_err(refusal)?;
            if (before.st_dev, before.st_ino, kind(&before))
                != (listed.st_dev, listed.st_ino, kind(&listed))
            {
                return Err("folders_changed");
            }
            if kind(&before) == FileType::Directory {
                let deeper = depth.checked_sub(1).ok_or("folders_too_large")?;
                into.push(Entry {
                    path: path.clone(),
                    file: None,
                });
                walk(&opened, &format!("{path}/"), deeper, left, into, watch)?;
                continue;
            }
            let data = whole(opened, &path, &before, left, watch)?;
            let runs = Mode::from_raw_mode(before.st_mode).contains(Mode::XUSR);
            into.push(Entry {
                path,
                file: Some(File { runs, data }),
            });
        }
        Ok(())
    }

    /// Reads an opened plain file with one name, refusing it when it changed while read.
    fn whole(
        opened: OwnedFd,
        path: &str,
        before: &Stat,
        left: &mut Left,
        watch: Watch<'_>,
    ) -> Result<Vec<u8>, &'static str> {
        if before.st_nlink != 1 {
            return Err("folders_link");
        }
        left.files = left.files.checked_sub(1).ok_or("folders_too_large")?;
        watch(Step::Opened(path)).map_err(|_| "folders_failed")?;
        let mut file = std::fs::File::from(opened);
        let mut data = Vec::new();
        (&mut file)
            .take(left.bytes as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|_| "folders_failed")?;
        let after = fstat(&file).map_err(refusal)?;
        let same = (after.st_size, after.st_mtime, after.st_mtime_nsec)
            == (before.st_size, before.st_mtime, before.st_mtime_nsec)
            && (after.st_ctime, after.st_ctime_nsec) == (before.st_ctime, before.st_ctime_nsec);
        if !same {
            return Err("folders_changed");
        }
        left.bytes = left
            .bytes
            .checked_sub(data.len())
            .ok_or("folders_too_large")?;
        match u64::try_from(after.st_size) == Ok(data.len() as u64) {
            true => Ok(data),
            false => Err("folders_changed"),
        }
    }
}

/// The read of a stored copy where no folder can be held open; the digest is what proves it,
/// and [`keep`] makes no copy here.
#[cfg(not(unix))]
mod walk {
    use std::fs;
    use std::io::Read as _;
    use std::path::Path;

    use super::{DEPTH_MAX, Entry, File, Left, Watch, shown};

    pub(super) fn read(
        root: &Path,
        left: &mut Left,
        into: &mut Vec<Entry>,
        _: Watch<'_>,
    ) -> Result<(), &'static str> {
        walk(root, "", DEPTH_MAX, left, into)
    }

    fn walk(
        folder: &Path,
        below: &str,
        depth: usize,
        left: &mut Left,
        into: &mut Vec<Entry>,
    ) -> Result<(), &'static str> {
        for entry in fs::read_dir(folder).map_err(|_| "folders_failed")? {
            let entry = entry.map_err(|_| "folders_failed")?;
            left.entries = left.entries.checked_sub(1).ok_or("folders_too_large")?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "folders_name")?;
            if !shown(&name) {
                return Err("folders_name");
            }
            let path = format!("{below}{name}");
            if (left.skipped)(&path) {
                left.left_out.push(path);
                continue;
            }
            let kind = entry.file_type().map_err(|_| "folders_failed")?;
            if kind.is_dir() {
                let deeper = depth.checked_sub(1).ok_or("folders_too_large")?;
                into.push(Entry {
                    path: path.clone(),
                    file: None,
                });
                walk(&entry.path(), &format!("{path}/"), deeper, left, into)?;
                continue;
            }
            if !kind.is_file() {
                return Err("folders_link");
            }
            left.files = left.files.checked_sub(1).ok_or("folders_too_large")?;
            let mut data = Vec::new();
            fs::File::open(entry.path())
                .and_then(|file| file.take(left.bytes as u64 + 1).read_to_end(&mut data))
                .map_err(|_| "folders_failed")?;
            left.bytes = left
                .bytes
                .checked_sub(data.len())
                .ok_or("folders_too_large")?;
            into.push(Entry {
                path,
                file: Some(File { runs: false, data }),
            });
        }
        Ok(())
    }
}
