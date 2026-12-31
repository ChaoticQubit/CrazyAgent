use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::time::Instant;

use kernel_processes::exec::Said;
use landing::Verb;

use super::super::activity::{self, Told};
use super::super::aside::late::Note;
use super::super::discarded_git;
use super::super::git::Git;
use super::super::records::Record;
use super::super::turn::Turn;
use super::super::{AgentCaps, now_ms};
use super::list::Bytes;
use super::lost::{self, Known, Loss, Lost};
use super::steps::{at, now};
use super::way::{Way, parted};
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
const NO_TIME: &str = "there was no time to keep all of them";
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
/// could not open, sorted and none of them in another one. Output: the paths, or the failure, also
/// when what git said does not tell for certain which folders it left out.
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
    let mut listed: Vec<Vec<u8>> = Vec::with_capacity(paths.len());
    for path in paths {
        if !listed.last().is_some_and(|last| below(last, &path)) {
            listed.push(path);
        }
    }
    Ok(listed)
}

/// Whether a path is in a folder that ends with a slash.
fn below(folder: &[u8], path: &[u8]) -> bool {
    folder.ends_with(b"/") && path.starts_with(folder)
}

/// A name in a folder and what stands there.
type Entry = (Vec<u8>, io::Result<Stood>);

/// A look through the ignored folders of a copy.
struct Walk<'a> {
    copy: Way<'a>,
    /// Where the mode of each folder is noted before the owner's rights to it are added, none
    /// for a look that changes nothing.
    note: Option<File>,
    /// Whether the time for the look is over.
    over: &'a dyn Fn() -> bool,
    /// Whether the look or what followed it ended for that.
    cut: bool,
    entered: BTreeSet<Vec<u8>>,
    looked_at: usize,
    found: Vec<(u64, Vec<u8>)>,
    lost: Lost,
}

impl<'a> Walk<'a> {
    fn new(copy: &'a Below, note: Option<File>, over: &'a dyn Fn() -> bool) -> Self {
        Self {
            copy: Way::new(copy),
            note,
            over,
            cut: false,
            entered: BTreeSet::new(),
            looked_at: 0,
            found: Vec::new(),
            lost: Lost::new(),
        }
    }

    fn loses(&mut self, path: &[u8], why: &'static str) {
        self.lost.insert(Loss::file(path, why));
    }

    /// Whether the time is over, which ends the look for good.
    fn ends(&mut self) -> bool {
        self.cut = self.cut || (self.over)();
        self.cut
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
            let (above, name) = parted(folder);
            if let Some(above) = self.copy.to(above)?
                && let Stood::Folder(mode) = above.stood(name)?
            {
                let mut line = serde_json::to_vec(&(mode, Bytes(folder.to_vec())))?;
                line.push(b'\n');
                note.write_all(&line)?;
                if mode & OWNERS != OWNERS {
                    note.sync_all()?;
                    above.set_mode(name, mode | OWNERS)?;
                    above.touch(name)?;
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

    /// The names a folder holds, no more than may still be looked at and one, each with what stands
    /// there. The rest is left out once the time is over.
    fn entries(&mut self, folder: &[u8]) -> io::Result<Vec<Entry>> {
        self.enter(folder)?;
        let most = LOOKED_AT_MAX - self.looked_at + 1;
        let Some(below) = self.copy.to(folder)? else {
            return Ok(Vec::new());
        };
        let names = below.names_up_to(b"", most)?.into_iter();
        let entries = names.take_while(|_| !(self.over)());
        Ok(entries
            .map(|(name, _)| {
                let stood = below.stood(&name);
                (name, stood)
            })
            .collect())
    }

    /// Finds every file and link below a folder, the folders tools make left out.
    fn folder(&mut self, top: &[u8]) {
        let mut folders = vec![top.to_vec()];
        while let Some(folder) = folders.pop() {
            let entries = match self.entries(&folder) {
                Ok(entries) => entries,
                Err(error) => {
                    self.lost.insert(Loss::folder(&folder, why(&error)));
                    continue;
                }
            };
            if self.ends() {
                return;
            }
            for (name, stood) in entries {
                if self.looked_at == LOOKED_AT_MAX {
                    self.lost.insert(Loss::folder(top, TOO_MANY));
                    return;
                }
                self.looked_at += 1;
                let path = [&folder[..], b"/", &name].concat();
                match stood {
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
            if self.ends() {
                return;
            }
            match path.strip_suffix(b"/") {
                Some(folder) => self.folder(folder),
                None => self.file(path),
            }
        }
    }

    /// The files that are kept, the smallest within the bounds, in the order of their paths. The
    /// others are lost.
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
        let mut kept: Vec<Vec<u8>> = found.into_iter().map(|(_, path)| path).collect();
        kept.sort();
        kept
    }
}

/// The paths git ignores in a copy, of those [`listed`] gives, without the folders tools make again.
fn worth_keeping(mut paths: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    paths.retain(|path| !path.strip_suffix(b"/").is_some_and(made));
    paths
}

/// Whether a path, that of a folder with a slash at its end, is one of those [`listed`] gives or in
/// one of them. Inputs: the paths and the one asked for.
fn among(listed: &[Vec<u8>], path: &[u8]) -> bool {
    let after = listed.partition_point(|listed| listed[..] <= *path);
    let last = after.checked_sub(1).map(|at| &listed[at]);
    last.is_some_and(|listed| listed == path || below(listed, path))
}

/// [`among`] for a path as a look gives it. Inputs: the paths, the one asked for and whether it is a
/// folder.
fn is_ignored(listed: &[Vec<u8>], path: &[u8], folder: bool) -> bool {
    match folder {
        true => among(listed, &[path, b"/"].concat()),
        false => among(listed, path),
    }
}

/// Notes what a copy holds beside what git ignores in it and what a discard loses, before it is staged
/// for the last time, so that a change after the note is seen by the note and one before it by the
/// staging. Inputs: the git, the record, the copy and what a discard loses so far. Output: the note,
/// none when not all of it could be looked at in the time of the git.
pub(super) fn noted(git: &Git<'_>, record: &Record, copy: &Below, lost: &Lost) -> Option<Note> {
    let ignored = listed(git, record, copy).unwrap_or_default();
    let lost = Known::of(lost);
    let left_out = |path: &[u8], folder: bool| {
        is_ignored(&ignored, path, folder) || (!folder && lost.holds(path))
    };
    Note::of(&AgentCaps::worktree(record), &|| git.over(), &left_out)
}

/// What tells whether a copy changed while the files git ignores were moved out of it: what it held
/// before that and what was ignored before the first of them went. Git is not asked what it ignores
/// after them, since an ignore file may be among those that are out and a folder that was closed may be
/// open.
pub(super) struct Moves {
    note: Option<Note>,
    listed: Vec<Vec<u8>>,
}

impl Moves {
    /// Whether a copy changed since it was noted, beside what a discard loses and the folders tools
    /// make again where git ignored them. A file that git ignored and that stands there again counts,
    /// since all others are out. Yes where that cannot be told in the time of the git. Inputs: the git,
    /// the record and what a discard loses.
    pub(super) fn changed_since(&self, git: &Git<'_>, record: &Record, lost: &Lost) -> bool {
        let every = lost::of_everything(lost, EVERY);
        let lost = Known::of(lost);
        let ignored = |path: &[u8], folder| is_ignored(&self.listed, path, folder);
        let left_out = |path: &[u8], folder: bool| match folder {
            true => (every || made(path)) && ignored(path, true),
            false => (every && ignored(path, false)) || lost.holds(path),
        };
        let beside = |path: &[u8], folder: bool| ignored(path, folder).then_some(folder);
        let copy = AgentCaps::worktree(record);
        let holds = |note: &Note| note.holds(&copy, &|| git.over(), &left_out, &beside);
        !self.note.as_ref().is_some_and(holds)
    }
}

/// Whether a file git ignores in an agent's copy may have changed after a moment. Folders
/// tools make again do not count, and what cannot be looked at in the time of the git does.
/// Inputs: the git, the agent's record and the moment in milliseconds since the epoch.
pub(in super::super) fn ignored_since(git: &Git<'_>, record: &Record, moment: u64) -> bool {
    let Ok(copy) = Below::open(&AgentCaps::worktree(record)) else {
        return true;
    };
    let Ok(paths) = listed(git, record, &copy) else {
        return true;
    };
    let over = || git.over();
    let mut walk = Walk::new(&copy, None, &over);
    walk.all(&worth_keeping(paths));
    if walk.cut || !walk.lost.is_empty() {
        return true;
    }
    let found = std::mem::take(&mut walk.found);
    let mut changed = |path: &[u8]| {
        let (folder, name) = parted(path);
        let folder = walk.copy.to(folder);
        let at = folder.and_then(|folder| folder.map_or(Ok(0), |folder| folder.changed_ms(name)));
        !at.is_ok_and(|at| at <= moment)
    };
    found.iter().any(|(_, path)| git.over() || changed(path))
}

/// What one of the host's own folders holds.
struct Kept {
    /// The folders at and below it, each before those in it.
    folders: Vec<Vec<u8>>,
    /// The files and links in them, sorted.
    files: Vec<Vec<u8>>,
}

/// Every folder, file and link at and below one of the host's own folders.
fn all_in(below: &Below, top: &[u8]) -> io::Result<Kept> {
    let mut way = Way::new(below);
    let (mut folders, mut files) = (Vec::new(), Vec::new());
    let mut next = vec![top.to_vec()];
    while let Some(folder) = next.pop() {
        if let Some(open) = way.to(&folder)? {
            for (name, _) in open.names(b"")? {
                let path = [&folder[..], b"/", &name].concat();
                match open.stood(&name)? {
                    Stood::Folder(_) => next.push(path),
                    Stood::Thing(_) => files.push(path),
                    Stood::Nothing => {}
                }
            }
            folders.push(folder);
        }
    }
    files.sort();
    Ok(Kept { folders, files })
}

/// Removes those of the host's own folders that hold nothing. Input: them, each before those in it.
fn emptied(below: &Below, folders: &[Vec<u8>]) {
    let mut way = Way::new(below);
    for folder in folders.iter().rev() {
        let (above, name) = parted(folder);
        if let Ok(Some(above)) = way.to(above) {
            let _ = above.remove_empty(name);
        }
    }
}

/// Moves one file to the same path below another folder, whose folders are made with a mode. A
/// folder that somebody took away since it was opened is looked for once more.
fn moved(
    from: &mut Way<'_>,
    old: &[u8],
    to: &mut Way<'_>,
    new: &[u8],
    mode: impl Fn(&[u8]) -> Option<u32>,
) -> io::Result<()> {
    let ((folder, old), (into, new)) = (parted(old), parted(new));
    let tried = |from: &mut Way<'_>, to: &mut Way<'_>| {
        let into = to.made(into, &mode)?;
        let folder = from.to(folder)?.ok_or(ErrorKind::NotFound)?;
        folder.rename(old, into, new)
    };
    match tried(from, to) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            from.anew();
            to.anew();
            tried(from, to)
        }
        done => done,
    }
}

impl AgentCaps {
    /// Moves the ignored files, and the git folder of an agent's own copy, that a stopped
    /// discard or restore left aside into the copies again, of every agent that is still open. It
    /// takes at most `back_within` for all of them, and every agent can be looked at meanwhile.
    /// Activity names the folder of those that stay aside. Input: the turn.
    pub(super) fn ignored_back(&self, held: &mut Turn<'_>) {
        let open = |record: &&Record| super::open(record).is_ok();
        let records: Vec<Record> = held.records.all().filter(open).cloned().collect();
        let until = now() + self.git_limits.back_within;
        held.apart(|| {
            for record in &records {
                if record.own_branch {
                    discarded_git::back_if_missing(record, &Self::worktree(record));
                }
                let set = record.root.join(".git").join(place(&record.id));
                if matches!(set.try_exists(), Ok(false)) {
                    continue;
                }
                match Ignored::open(record) {
                    Ok(ignored) => self.back_until(&ignored, record, until),
                    Err(code) => eprintln!("{code} id={}", record.id),
                }
            }
        });
    }

    /// Moves an agent's ignored files into its copy again within `back_within`. Activity names the
    /// folder of those that stay aside, which the next start moves.
    pub(super) fn back(&self, ignored: &Ignored, record: &Record) {
        let until = now() + self.git_limits.back_within;
        self.back_until(ignored, record, until);
    }

    fn back_until(&self, ignored: &Ignored, record: &Record, until: Instant) {
        if let Some(place) = ignored.put_back(&|| now() >= until) {
            let told = Told::Aside(&place);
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
    /// make again and the largest files past the bound stay in the copy, and so does what is left
    /// when the time of the git is over. A folder that is closed to its owner is opened for the move
    /// and has its mode again once its files are back. Inputs: the git, the record and what the copy
    /// was noted to hold. Output: what a discard then loses of them, and what tells whether the copy
    /// changed since that note.
    pub(super) fn set_aside(
        &self,
        git: &Git<'_>,
        record: &Record,
        note: Option<Note>,
    ) -> (Lost, Moves) {
        let (listed, lost) = match listed(git, record, &self.copy) {
            Ok(listed) => {
                let lost = self.kept_aside(git, worth_keeping(listed.clone()));
                (listed, lost)
            }
            Err(_) => {
                let lost = Loss::everything(EVERY, "Git could not list them");
                (Vec::new(), Lost::from([lost]))
            }
        };
        (lost, Moves { note, listed })
    }

    /// Moves ignored files as [`Ignored::set_aside`] does. Inputs: the git and the paths. Output:
    /// what a discard then loses of them.
    fn kept_aside(&self, git: &Git<'_>, paths: Vec<Vec<u8>>) -> Lost {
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
        let over = || git.over();
        let mut walk = Walk::new(&self.copy, Some(note), &over);
        walk.all(&paths);
        let mut aside = Way::new(&self.git);
        for path in walk.kept() {
            if walk.ends() {
                break;
            }
            let to = [&part[..], b"/", &path].concat();
            match moved(&mut walk.copy, &path, &mut aside, &to, |_| Some(OWNERS)) {
                Ok(()) => at("ignored file out"),
                Err(error) => walk.loses(&path, why(&error)),
            }
        }
        if walk.cut {
            walk.lost.insert(Loss::everything(EVERY, NO_TIME));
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
        let mut walk = Walk::new(&self.copy, Some(note), &over);
        let mut aside = Way::new(&self.git);
        for path in files {
            if walk.ends() {
                return (Some(number), false);
            }
            let to = [&part[..], b"/", path].concat();
            let folder = parted(path).0;
            let entered = match folder.is_empty() {
                true => Ok(()),
                false => walk.enter(folder),
            };
            let out = entered
                .and_then(|()| moved(&mut walk.copy, path, &mut aside, &to, |_| Some(OWNERS)));
            if let Err(error) = out {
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
        let removed = all_in(&self.git, &part).and_then(|Kept { folders, files }| {
            let mut way = Way::new(&self.git);
            for path in files {
                let (folder, name) = parted(&path);
                let folder = way.to(folder)?.ok_or(ErrorKind::NotFound)?;
                folder.remove_own(name)?;
            }
            emptied(&self.git, &folders);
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
        let mut way = Way::new(&self.copy);
        for (path, had) in folders {
            let (above, name) = parted(path);
            let given = way.to(above).and_then(|above| {
                let Some(above) = above else {
                    return Ok(());
                };
                match above.stood(name)? {
                    Stood::Folder(now) if wanted(now, *had) != now => {
                        above.set_mode(name, wanted(now, *had))
                    }
                    _ => Ok(()),
                }
            });
            if let Err(error) = given {
                eprintln!("agents_put_back_failed mode {}", error.kind());
            }
        }
    }

    /// Moves every file that was set aside into the copy again, replacing nothing, and gives
    /// its folders the modes they had, also when the time is over before the last file. Input:
    /// whether it is. Output: the folder, from the project's, of those that stay aside since their
    /// place is taken or the time was over, none when all are back.
    pub(super) fn put_back(&self, over: &dyn Fn() -> bool) -> Option<PathBuf> {
        if let Err(error) = self.parts_back(over) {
            eprintln!("agents_put_back_failed {}", error.kind());
        }
        let place = self.place.as_bytes();
        let _ = self.git.remove_empty(place);
        let left = !matches!(self.git.stood(place), Ok(Stood::Nothing));
        left.then(|| PathBuf::from(".git").join(&self.place))
    }

    fn parts_back(&self, over: &dyn Fn() -> bool) -> io::Result<()> {
        let parts = self.parts()?;
        let modes = self.modes(&parts)?;
        self.give_modes(modes.iter(), |now, _| now | OWNERS);
        let mut newest_first = parts.iter().rev();
        let back =
            newest_first.try_for_each(|part| self.part_back(&self.part(*part), &modes, over));
        self.give_modes(modes.iter().rev(), |_, had| had);
        back?;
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

    /// Whether a file that was set aside is in the copy again with the same bytes and mode, as a file
    /// git tracks in a folder it could not open is after a restore. Inputs: its path there and in the
    /// copy.
    fn is_there(&self, path: &[u8], to: &[u8]) -> io::Result<bool> {
        let (Some(mut aside), Some(mut there)) = (self.git.file(path)?, self.copy.file(to)?) else {
            return Ok(false);
        };
        let of = |file: &File| file.metadata().map(|of| (of.len(), of.permissions()));
        let aside_of = of(&aside)?;
        if aside_of != of(&there)? || aside_of.0 > BYTES_MAX {
            return Ok(false);
        }
        let (mut kept, mut found) = (Vec::new(), Vec::new());
        aside.read_to_end(&mut kept)?;
        there.read_to_end(&mut found)?;
        Ok(kept == found)
    }

    /// Moves the files of one part back until the time is over, the ignore files first, so that what
    /// stays in the copy stays ignored. Inputs: the part, the modes the
    /// folders of the copy had and whether it is.
    fn part_back(
        &self,
        part: &[u8],
        modes: &BTreeMap<Vec<u8>, u32>,
        over: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        if over() {
            return Ok(());
        }
        let Kept { folders, mut files } = all_in(&self.git, part)?;
        files.sort_by_key(|path| parted(path).1 != b".gitignore");
        let (mut aside, mut copy) = (Way::new(&self.git), Way::new(&self.copy));
        for path in files.iter().take_while(|_| !over()) {
            let to = &path[part.len() + 1..];
            let mode = |folder: &[u8]| modes.get(folder).map(|mode| mode | OWNERS);
            match moved(&mut aside, path, &mut copy, to, mode) {
                Ok(()) => at("ignored file back"),
                Err(_) if self.is_there(path, to).unwrap_or(false) => self.git.remove_own(path)?,
                Err(error) => eprintln!("agents_put_back_failed {}", error.kind()),
            }
        }
        emptied(&self.git, &folders);
        Ok(())
    }
}
