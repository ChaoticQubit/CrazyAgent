use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::path::PathBuf;

use kernel_processes::exec::Said;
use landing::Verb;

use super::super::activity::{self, Told};
use super::super::discarded_git;
use super::super::git::Git;
use super::super::records::Record;
use super::super::{AgentCaps, Held, now_ms};
use super::list::Bytes;
use super::lost::{self, Loss, Lost};
use super::steps::at;
use kernel_storage::folder::{Below, Stood, folders_of};

/// The refusal when a copy's ignored files could not all be set aside.
pub(super) const NOT_KEPT: &str = "agents_ignored_files_not_kept";

/// The folders that tools make again, which are not kept when git ignores them whole.
const MADE: [&[u8]; 20] = [
    b"node_modules",
    b"target",
    b"dist",
    b"build",
    b".next",
    b".nuxt",
    b".svelte-kit",
    b".turbo",
    b".cache",
    b".parcel-cache",
    b".venv",
    b"venv",
    b"__pycache__",
    b".pytest_cache",
    b".mypy_cache",
    b".ruff_cache",
    b".tox",
    b".gradle",
    b"DerivedData",
    b"Pods",
];

/// The most bytes and files of one copy that are kept, the smallest files first.
const BYTES_MAX: u64 = 64 * 1024 * 1024;
const FILES_MAX: usize = 4_096;

/// The most entries of a copy's ignored folders that are looked at.
const LOOKED_AT_MAX: usize = 20_000;

const TOO_MANY: &str = "too many files to look through, so not all of them are kept";
const OVER: &str = "over the 64 MB or 4,096 files that are kept of what Git ignores";
/// What stands for all ignored files.
const EVERY: &str = "Every file Git ignores";

/// The rights of its owner a folder needs for its files to be moved.
const OWNERS: u32 = 0o700;

/// What git says of a folder it cannot open, before its name.
const UNOPENED: &[u8] = b"warning: could not open directory '";

/// The failure of a list of ignored files that may not be all of them.
const UNCLEAR: &str = "agents_ignored_files_unclear";

/// The most bytes read of a note of modes.
const NOTE_BYTES_MAX: u64 = 16 * 1024 * 1024;

/// The folder of an agent's ignored files, from the project's git folder.
fn place(id: &str) -> String {
    format!("crazyagent-ignored-{id}")
}

/// Why a path could not be kept, in words.
fn why(error: &io::Error) -> &'static str {
    match error.kind() {
        ErrorKind::PermissionDenied => "no permission to open or move it",
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => "the disk is full",
        _ => "it could not be moved",
    }
}

fn made(path: &[u8]) -> bool {
    let name = path.rsplit(|byte| *byte == b'/').next().unwrap_or(path);
    MADE.contains(&name)
}

/// The folders of the copy git said it could not open, each on a line of its own. Inputs: the
/// copy and what git said. Output: the folders, a slash at the end of each, none when git said
/// anything else, when a line names no folder that is closed, or when some of it was lost.
pub(super) fn unopened(copy: &Below, said: &Said) -> Option<Vec<Vec<u8>>> {
    if !said.whole {
        return None;
    }
    let mut folders = Vec::new();
    for line in said.data.split_inclusive(|byte| *byte == b'\n') {
        let named = line.strip_suffix(b"\n")?.strip_prefix(UNOPENED)?;
        let quote = named.iter().rposition(|byte| *byte == b'\'')?;
        let folder = named[..quote].strip_suffix(b"/")?;
        if !matches!(copy.stood(folder), Ok(Stood::Folder(_))) || copy.names(folder).is_ok() {
            return None;
        }
        folders.push([folder, b"/"].concat());
    }
    Some(folders)
}

/// The paths git ignores in a copy, a folder with a slash at its end, and the folders git
/// could not open. Output: the paths, or the failure, also when what git said does not tell for
/// certain which folders it left out.
pub(super) fn listed(
    git: &Git<'_>,
    record: &Record,
    copy: &Below,
) -> Result<Vec<Vec<u8>>, &'static str> {
    let lease = AgentCaps::lease(record);
    let (out, said) = git.run(&Verb::Ignored { lease })?.heard()?;
    let mut paths = unopened(copy, &said).ok_or(UNCLEAR)?;
    if !out.is_empty() {
        let ended = out.strip_suffix(b"\0").ok_or(UNCLEAR)?;
        paths.extend(ended.split(|byte| *byte == 0).map(<[u8]>::to_vec));
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// A look through the ignored folders of a copy.
struct Walk<'a> {
    copy: &'a Below,
    /// Where the mode of each folder is noted before the owner's rights to it are added, none
    /// for a look that changes nothing.
    note: Option<File>,
    entered: BTreeSet<Vec<u8>>,
    looked_at: usize,
    found: Vec<(u64, Vec<u8>)>,
    lost: Lost,
}

impl<'a> Walk<'a> {
    fn new(copy: &'a Below, note: Option<File>) -> Self {
        Self {
            copy,
            note,
            entered: BTreeSet::new(),
            looked_at: 0,
            found: Vec::new(),
            lost: Lost::new(),
        }
    }

    fn loses(&mut self, path: &[u8], why: &'static str) {
        self.lost.insert(Loss::file(path, why));
    }

    /// Makes sure a folder and those it is in can be read and changed.
    fn enter(&mut self, folder: &[u8]) -> io::Result<()> {
        let Some(note) = &mut self.note else {
            return Ok(());
        };
        for folder in folders_of(folder).chain([folder]) {
            if self.entered.contains(folder) {
                continue;
            }
            if let Stood::Folder(mode) = self.copy.stood(folder)? {
                let mut line = serde_json::to_vec(&(mode, Bytes(folder.to_vec())))?;
                line.push(b'\n');
                note.write_all(&line)?;
                if mode & OWNERS != OWNERS {
                    note.sync_all()?;
                    self.copy.set_mode(folder, mode | OWNERS)?;
                }
            }
            self.entered.insert(folder.to_vec());
        }
        Ok(())
    }

    /// Finds one file or link with its size.
    fn file(&mut self, path: &[u8]) {
        let parent = folders_of(path).last();
        let entered = parent.map_or(Ok(()), |parent| self.enter(parent));
        match entered.and_then(|()| self.copy.stood(path)) {
            Ok(Stood::Thing(mark)) => self.found.push((mark.size(), path.to_vec())),
            Ok(_) => {}
            Err(error) => self.loses(path, why(&error)),
        }
    }

    /// Finds every file and link below a folder, the folders tools make left out.
    fn folder(&mut self, top: &[u8]) {
        let mut folders = vec![top.to_vec()];
        while let Some(folder) = folders.pop() {
            let shown = [&folder[..], b"/"].concat();
            let names = self.enter(&folder).and_then(|()| self.copy.names(&folder));
            let names = match names {
                Ok(names) => names,
                Err(error) => {
                    self.lost.insert(Loss::folder(&folder, why(&error)));
                    continue;
                }
            };
            for (name, _) in names {
                if self.looked_at == LOOKED_AT_MAX {
                    self.lost.insert(Loss::folder(top, TOO_MANY));
                    return;
                }
                self.looked_at += 1;
                let path = [&shown[..], &name].concat();
                match self.copy.stood(&path) {
                    Ok(Stood::Folder(_)) if made(&name) => {}
                    Ok(Stood::Folder(_)) => folders.push(path),
                    Ok(Stood::Thing(mark)) => self.found.push((mark.size(), path)),
                    Ok(Stood::Nothing) => {}
                    Err(error) => self.loses(&path, why(&error)),
                }
            }
        }
    }

    fn all(&mut self, paths: &[Vec<u8>]) {
        for path in paths {
            match path.strip_suffix(b"/") {
                Some(folder) => self.folder(folder),
                None => self.file(path),
            }
        }
    }

    /// The files that are kept, smallest first, within the bounds. The others are lost.
    fn kept(&mut self) -> Vec<Vec<u8>> {
        let mut found = std::mem::take(&mut self.found);
        found.sort();
        let mut bytes = 0_u64;
        let within = found.iter().take(FILES_MAX).take_while(|(size, _)| {
            bytes = bytes.saturating_add(*size);
            bytes <= BYTES_MAX
        });
        let over = found.split_off(within.count());
        let over = over.iter().map(|(_, path)| Loss::file(path, OVER));
        lost::add(&mut self.lost, over);
        found.into_iter().map(|(_, path)| path).collect()
    }
}

/// Whether a file git ignores in an agent's copy may have changed after a moment. Folders
/// tools make again do not count, and what cannot be looked at does. Inputs: the git, the
/// agent's record and the moment in milliseconds since the epoch.
pub(in super::super) fn ignored_since(git: &Git<'_>, record: &Record, moment: u64) -> bool {
    let Ok(copy) = Below::open(&AgentCaps::worktree(record)) else {
        return true;
    };
    let Ok(mut paths) = listed(git, record, &copy) else {
        return true;
    };
    paths.retain(|path| !path.strip_suffix(b"/").is_some_and(made));
    let mut walk = Walk::new(&copy, None);
    walk.all(&paths);
    let changed = |path: &[u8]| !copy.changed_ms(path).is_ok_and(|at| at <= moment);
    !walk.lost.is_empty() || walk.found.iter().any(|(_, path)| changed(path))
}

/// Every file and link below a folder of the host's own.
fn files_in(below: &Below, folder: &[u8], files: &mut Vec<Vec<u8>>) -> io::Result<()> {
    let mut folders = vec![folder.to_vec()];
    while let Some(folder) = folders.pop() {
        for (name, _) in below.names(&folder)? {
            let path = [&folder[..], b"/", &name].concat();
            match below.stood(&path)? {
                Stood::Folder(_) => folders.push(path),
                Stood::Thing(_) => files.push(path),
                Stood::Nothing => {}
            }
        }
    }
    Ok(())
}

/// Moves one file to the same path below another folder, whose folders are made with a mode.
fn moved(
    from: &Below,
    old: &[u8],
    to: &Below,
    new: &[u8],
    mode: impl Fn(&[u8]) -> Option<u32>,
) -> io::Result<()> {
    if let Some(folder) = folders_of(new).last() {
        to.make(folder, mode)?;
    }
    from.rename(old, to, new)
}

impl AgentCaps {
    /// Moves the ignored files, and the git folder of an agent's own copy, that a stopped
    /// discard or restore left aside into the copies again, of every agent that is still open. Activity names the folder of those that stay
    /// aside. Input: what is held.
    pub(super) fn ignored_back(&self, held: &Held) {
        for record in held
            .records
            .all()
            .filter(|record| super::open(record).is_ok())
        {
            if record.own_branch {
                discarded_git::back_if_missing(record, &Self::worktree(record));
            }
            let set = record.root.join(".git").join(place(&record.id));
            if matches!(set.try_exists(), Ok(false)) {
                continue;
            }
            match Ignored::open(record) {
                Ok(ignored) => self.back(&ignored, record),
                Err(code) => eprintln!("{code} id={}", record.id),
            }
        }
    }

    /// Moves an agent's ignored files into its copy again. Activity names the folder of those
    /// that stay aside.
    pub(super) fn back(&self, ignored: &Ignored, record: &Record) {
        if let Some(place) = ignored.put_back() {
            let told = Told::Left(std::slice::from_ref(&place));
            activity::tell(self.layout.state_root(), record, told, now_ms());
        }
    }
}

/// An agent's ignored files outside its copy, in numbered parts, each with a note of the modes
/// the folders of its files had.
pub(super) struct Ignored {
    git: Below,
    pub(super) copy: Below,
    place: String,
}

impl Ignored {
    /// Opens the folders the files move between. Input: the agent's record.
    pub(super) fn open(record: &Record) -> Result<Self, &'static str> {
        let project = Below::open(&record.root).map_err(|_| NOT_KEPT)?;
        let git = project.below(b".git").ok().flatten().ok_or(NOT_KEPT)?;
        let copy = Below::open(&AgentCaps::worktree(record)).map_err(|_| NOT_KEPT)?;
        let place = place(&record.id);
        Ok(Self { git, copy, place })
    }

    /// The numbers of the parts there are.
    fn parts(&self) -> io::Result<BTreeSet<u32>> {
        let names = self.git.names(self.place.as_bytes())?;
        let number = |name: Vec<u8>| {
            let name = String::from_utf8(name).ok()?;
            name.trim_end_matches(".modes").parse().ok()
        };
        Ok(names
            .into_iter()
            .filter_map(|(name, _)| number(name))
            .collect())
    }

    fn part(&self, number: u32) -> Vec<u8> {
        format!("{}/{number}", self.place).into_bytes()
    }

    fn note(&self, number: u32) -> Vec<u8> {
        format!("{}/{number}.modes", self.place).into_bytes()
    }

    /// Makes the folder and the note of the next part. Output: its number, the folder and the
    /// note.
    fn next_part(&self) -> io::Result<(u32, Vec<u8>, File)> {
        let number = self.parts()?.last().map_or(1, |last| last + 1);
        let part = self.part(number);
        self.git.make(&part, |_| Some(OWNERS))?;
        Ok((number, part, self.git.create(&self.note(number))?))
    }

    /// Moves the files git ignores out of the copy to a folder of the agent's under the
    /// project's git folder, by renames, so they take no more room than before. What tools
    /// make again and the largest files past the bound stay in the copy. A folder that is
    /// closed to its owner is opened for the move and has its mode again once its files are
    /// back. Output: what a discard then loses of them.
    pub(super) fn set_aside(&self, git: &Git<'_>, record: &Record) -> Lost {
        let Ok(mut paths) = listed(git, record, &self.copy) else {
            return Lost::from([Loss::everything(EVERY, "Git could not list them")]);
        };
        paths.retain(|path| !path.strip_suffix(b"/").is_some_and(made));
        if paths.is_empty() {
            return Lost::new();
        }
        let (_, part, note) = match self.next_part() {
            Ok(next) => next,
            Err(error) => {
                let why = match error.kind() {
                    ErrorKind::StorageFull | ErrorKind::QuotaExceeded => why(&error),
                    _ => "the project's .git folder could not be written to",
                };
                return Lost::from([Loss::everything(EVERY, why)]);
            }
        };
        let mut walk = Walk::new(&self.copy, Some(note));
        walk.all(&paths);
        for path in walk.kept() {
            let to = [&part[..], b"/", &path].concat();
            match moved(&self.copy, &path, &self.git, &to, |_| Some(OWNERS)) {
                Ok(()) => at("ignored file out"),
                Err(error) => walk.loses(&path, why(&error)),
            }
        }
        walk.lost
    }

    /// The Git repositories in the copy beside its own, and what could not be looked through for
    /// them within the time of the git. What git ignores is not looked into.
    pub(super) fn repositories(&self, git: &Git<'_>, record: &Record) -> Lost {
        let ignored = listed(git, record, &self.copy).unwrap_or_default();
        lost::repositories(&self.copy, &ignored, || git.over())
    }

    /// Moves files of the copy out of it to a part of their own, until the time for it is over.
    /// Inputs: their paths and whether it is. Output: the part, none when there is no room for
    /// one, and whether every file is out.
    pub(super) fn moved_out(
        &self,
        files: &[Vec<u8>],
        over: impl Fn() -> bool,
    ) -> (Option<u32>, bool) {
        let Ok((number, part, note)) = self.next_part() else {
            return (None, false);
        };
        let mut walk = Walk::new(&self.copy, Some(note));
        let mut made = None;
        let mut out = |path: &[u8]| {
            let folder = folders_of(path).last();
            if let Some(folder) = folder.filter(|_| made != folder.map(<[u8]>::to_vec)) {
                walk.enter(folder)?;
                let folder = [&part[..], b"/", folder].concat();
                self.git.make(&folder, |_| Some(OWNERS))?;
            }
            made = folder.map(<[u8]>::to_vec);
            let to = [&part[..], b"/", path].concat();
            self.copy.rename(path, &self.git, &to)
        };
        for path in files {
            if over() {
                return (Some(number), false);
            }
            if let Err(error) = out(path) {
                eprintln!("agents_large_file_stays {}", error.kind());
                return (Some(number), false);
            }
            at("large file out");
        }
        (Some(number), true)
    }

    /// Deletes the files of a part for good. Input: the part, none for nothing to delete.
    pub(super) fn dropped(&self, part: Option<u32>) {
        let Some(number) = part else {
            return;
        };
        let part = self.part(number);
        let mut files = Vec::new();
        let removed = files_in(&self.git, &part, &mut files).and_then(|()| {
            files
                .iter()
                .try_for_each(|path| self.git.remove_own(path))?;
            self.git.remove_empty_all(&part);
            self.git.remove_own(&self.note(number))
        });
        if let Err(error) = removed {
            eprintln!("agents_large_file_kept {}", error.kind());
        }
        let _ = self.git.remove_empty(self.place.as_bytes());
    }

    /// The modes the folders of the parts had, those of the latest part first.
    fn modes(&self, parts: &BTreeSet<u32>) -> io::Result<BTreeMap<Vec<u8>, u32>> {
        let mut modes = BTreeMap::new();
        for number in parts {
            let Some(note) = self.git.file(&self.note(*number))? else {
                continue;
            };
            let mut text = Vec::new();
            note.take(NOTE_BYTES_MAX).read_to_end(&mut text)?;
            let lines = text.split(|byte| *byte == b'\n');
            for (mode, Bytes(path)) in lines.filter_map(|line| serde_json::from_slice(line).ok()) {
                modes.insert(path, mode);
            }
        }
        Ok(modes)
    }

    /// Gives each folder of the copy that is not as `wanted` says that mode, in the order
    /// given: rights are added from the outermost folder in, and taken from the innermost out.
    fn give_modes<'m>(
        &self,
        folders: impl Iterator<Item = (&'m Vec<u8>, &'m u32)>,
        wanted: impl Fn(u32, u32) -> u32,
    ) {
        for (path, had) in folders {
            let given = match self.copy.stood(path) {
                Ok(Stood::Folder(now)) if wanted(now, *had) != now => {
                    self.copy.set_mode(path, wanted(now, *had))
                }
                Ok(_) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = given {
                eprintln!("agents_put_back_failed mode {}", error.kind());
            }
        }
    }

    /// Moves every file that was set aside into the copy again, replacing nothing, and gives
    /// its folders the modes they had. Output: the folder, from the project's, of those whose
    /// place is taken, none when all are back.
    pub(super) fn put_back(&self) -> Option<PathBuf> {
        if let Err(error) = self.parts_back() {
            eprintln!("agents_put_back_failed {}", error.kind());
        }
        let place = self.place.as_bytes();
        let _ = self.git.remove_empty(place);
        let left = !matches!(self.git.stood(place), Ok(Stood::Nothing));
        left.then(|| PathBuf::from(".git").join(&self.place))
    }

    fn parts_back(&self) -> io::Result<()> {
        let parts = self.parts()?;
        let modes = self.modes(&parts)?;
        self.give_modes(modes.iter(), |now, _| now | OWNERS);
        for number in parts.iter().rev() {
            let part = self.part(*number);
            let mut files = Vec::new();
            files_in(&self.git, &part, &mut files)?;
            for path in files {
                let to = &path[part.len() + 1..];
                let mode = |folder: &[u8]| modes.get(folder).map(|mode| mode | OWNERS);
                match moved(&self.git, &path, &self.copy, to, mode) {
                    Ok(()) => at("ignored file back"),
                    Err(error) => eprintln!("agents_put_back_failed {}", error.kind()),
                }
            }
            self.git.remove_empty_all(&part);
        }
        self.give_modes(modes.iter().rev(), |_, had| had);
        for number in parts {
            if let Stood::Nothing = self.git.stood(&self.part(number))? {
                match self.git.remove_own(&self.note(number)) {
                    Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
        }
        Ok(())
    }
}
