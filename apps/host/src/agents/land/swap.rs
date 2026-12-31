use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use landing::Verb;
use landing::diff::{RawChange, Status};

use super::super::git::Git;
use super::in_the_way::{IN_THE_WAY, SUBMODULE};
use super::list::{
    Bytes, Entry, Folder, INDEX_LOCK as LOCK, List, Lock, Now, Stage, Was, holds_next,
};
use super::steps::at;
use crate::own_lock::probe;
use kernel_storage::folder::{Below, Mark, Names, Stood, beside, folders_of};

/// The refusal when a file changed between the look at it and its turn.
pub(super) const CHANGED: &str = "agents_your_files_changed";

/// The refusal when a file git wrote for a change is not the one the list names any more.
const NEW_CHANGED: &str = "agents_new_files_changed";

/// The refusal when the disk or a folder does not take a file.
pub(super) const UNWRITTEN: &str = "agents_landing_write_failed";

const FOLDER_UNSAFE: &str = "agents_project_folder_unsafe";
const HEAD_LOCK: &[u8] = b"HEAD.lock";

/// The most time between the two locks git makes to move the branch a project is on.
const ONE_MOVE: Duration = Duration::from_secs(1);
const KEPT_NAMES_MAX: usize = 100;

/// What a finished or undone change left of the owner's files.
pub(super) struct Left {
    /// The paths of the list that are not settled yet.
    pub(super) unsettled: BTreeSet<Vec<u8>>,
    /// The folders with files of the owner's that wait to be put back or kept, from the
    /// project's folder.
    pub(super) waiting: Vec<PathBuf>,
    /// The folder something newer of the owner's was moved to, from the project's folder.
    pub(super) kept: Option<PathBuf>,
    /// Whether a folder of the change's own could not be looked at.
    pub(super) unread: bool,
}

impl Left {
    /// Whether every file of the owner's is in its place or the kept folder.
    pub(super) fn whole(&self) -> bool {
        self.unsettled.is_empty() && self.waiting.is_empty() && !self.unread
    }
}

/// The files of one change of a project: the owner's older ones, moved to a folder of the
/// change's own under the project's git folder, and the new ones git wrote into another.
/// Every step is a rename that replaces nothing, so at any moment each file is whole at one
/// of the places the list names.
pub(super) struct Swap<'a> {
    list: &'a List,
    project: Below,
    git: Below,
}

/// What the paths of a change held before git looked at them.
pub(super) type Seen = BTreeMap<Vec<u8>, Was>;

fn stage_error(error: &io::Error) -> &'static str {
    match error.kind() {
        ErrorKind::AlreadyExists
        | ErrorKind::NotFound
        | ErrorKind::NotADirectory
        | ErrorKind::DirectoryNotEmpty => CHANGED,
        kind => {
            eprintln!("{UNWRITTEN} {kind}");
            UNWRITTEN
        }
    }
}

/// Whether two files hold the same bytes.
pub(super) fn same_files(one: File, other: File) -> io::Result<bool> {
    if one.metadata()?.len() != other.metadata()?.len() {
        return Ok(false);
    }
    let (mut one, mut other) = (io::BufReader::new(one), io::BufReader::new(other));
    let (mut left, mut right) = (Vec::new(), Vec::new());
    loop {
        left.clear();
        right.clear();
        one.by_ref().take(1 << 16).read_to_end(&mut left)?;
        other.by_ref().take(1 << 16).read_to_end(&mut right)?;
        if left != right {
            return Ok(false);
        }
        if left.is_empty() {
            return Ok(true);
        }
    }
}

/// The name of the folder a change's private index is in.
pub(crate) fn lease_name(name: &str) -> String {
    format!("crazyagent-owner-{name}")
}

/// Where a change's private index is, below the project's git folder.
pub(crate) fn next_index(name: &str) -> Vec<u8> {
    format!("worktrees/{}/index", lease_name(name)).into_bytes()
}

/// The name of a change's folder under the project's git folder.
fn work_name(name: &str) -> String {
    format!("crazyagent-kept-{name}")
}

impl<'a> Swap<'a> {
    /// Opens the folders a change works in. Input: its list. Output: the refusal when the
    /// project or its git folder is absent or a link.
    pub(super) fn open(list: &'a List) -> Result<Self, &'static str> {
        let project = Below::open(&list.root).map_err(|_| FOLDER_UNSAFE)?;
        let git = project.below(b".git").ok().flatten().ok_or(FOLDER_UNSAFE)?;
        Ok(Self { list, project, git })
    }

    fn work(&self, part: &str, path: &[u8]) -> Vec<u8> {
        let mut full = format!("{}/{part}", work_name(&self.list.name)).into_bytes();
        if !path.is_empty() {
            full.push(b'/');
            full.extend_from_slice(path);
        }
        full
    }

    /// The folder git writes the new files into, below the project's own folder of the host's,
    /// where confined git may also write a link.
    fn staging_folder(&self) -> String {
        let own = kernel_common::names::CRAZYAGENT_DIRECTORY;
        format!("{own}/landing-{}", self.list.name)
    }

    fn staged(&self, path: &[u8]) -> Vec<u8> {
        [self.staging_folder().as_bytes(), b"/", path].concat()
    }

    /// Makes the folder git writes the new files into. Output: its path, or the refusal.
    pub(super) fn staging(&self) -> Result<PathBuf, &'static str> {
        let folder = self.staging_folder();
        let made = self.project.make(folder.as_bytes(), |_| None);
        made.map_err(|error| stage_error(&error))?;
        Ok(self.list.root.join(folder))
    }

    /// What stands at each path of a change. Input: its raw records.
    pub(super) fn seen(&self, changes: &[RawChange<'_>]) -> Result<Seen, &'static str> {
        let mut names = Names::default();
        changes
            .iter()
            .map(|change| Ok((change.path.to_vec(), self.was(&mut names, change.path)?)))
            .collect::<io::Result<_>>()
            .map_err(|_| IN_THE_WAY)
    }

    fn was(&self, names: &mut Names, path: &[u8]) -> io::Result<Was> {
        Ok(match self.project.stood(path)? {
            Stood::Nothing => Was::Nothing,
            Stood::Folder(mode) => Was::Folder(mode),
            Stood::Thing(mark) => Was::Thing(Bytes(names.real(&self.project, path)?), mark),
        })
    }

    /// Everything git wrote into the private folder.
    fn written(&self) -> io::Result<BTreeMap<Vec<u8>, Now>> {
        let mut written = BTreeMap::new();
        let mut folders = vec![Vec::new()];
        while let Some(folder) = folders.pop() {
            let mut full = self.staged(&folder);
            if folder.is_empty() {
                full.pop();
            }
            let held = self.project.names(&full)?;
            if held.is_empty() && !folder.is_empty() {
                written.insert(folder.clone(), Now::Folder);
            }
            for (name, _) in held {
                let path = if folder.is_empty() {
                    name
                } else {
                    [folder.as_slice(), b"/", &name].concat()
                };
                match self.project.stood(&self.staged(&path))? {
                    Stood::Folder(_) => folders.push(path),
                    Stood::Thing(mark) => {
                        written.insert(path, Now::Thing(mark));
                    }
                    Stood::Nothing => return Err(ErrorKind::NotFound.into()),
                }
            }
        }
        Ok(written)
    }

    /// What the change does at each path and the folders on the way, from what stood there
    /// and what git wrote. A path the owner's index does not hold as `old` does is not
    /// removed. A file at a path git spelled another way than the records is one of those that
    /// were looked at, or the change is refused. Inputs: the git, the raw records and what stood there.
    pub(super) fn entries(
        &self,
        git: &Git<'_>,
        old: &str,
        changes: &[RawChange<'_>],
        mut seen: Seen,
    ) -> Result<(Vec<Entry>, Vec<Folder>), &'static str> {
        let differs = git.output(&Verb::StagedNames {
            commit: old.to_owned(),
        })?;
        let differs: BTreeSet<&[u8]> = differs.split(|byte| *byte == 0).collect();
        let mut names = Names::default();
        let mut all = BTreeMap::new();
        let known: BTreeSet<Mark> = seen
            .values()
            .filter_map(|was| match was {
                Was::Thing(_, mark) => Some(*mark),
                Was::Nothing | Was::Folder(_) => None,
            })
            .collect();
        for change in changes {
            if change.status != Status::Deleted || differs.contains(change.path) {
                continue;
            }
            match seen.remove(change.path) {
                None | Some(Was::Nothing) => {}
                Some(Was::Folder(_)) if change.old_mode != SUBMODULE => {}
                Some(was) => {
                    all.insert(change.path.to_vec(), (was, Now::Nothing));
                }
            }
        }
        let written = self.written().map_err(|error| stage_error(&error))?;
        for (path, now) in written {
            let was = match seen.remove(&path) {
                Some(was) => was,
                None => match self.was(&mut names, &path).map_err(|_| IN_THE_WAY)? {
                    Was::Thing(_, mark) if !known.contains(&mark) => return Err(IN_THE_WAY),
                    was => was,
                },
            };
            all.insert(path, (was, now));
        }
        let mut folders = BTreeMap::new();
        for folder in all.keys().flat_map(|path| folders_of(path)) {
            if folders.contains_key(folder) {
                continue;
            }
            let had = match self.project.stood(folder).map_err(|_| IN_THE_WAY)? {
                Stood::Folder(mode) => {
                    let name = names.real(&self.project, folder);
                    Some((Bytes(name.map_err(|_| IN_THE_WAY)?), mode))
                }
                _ => None,
            };
            folders.insert(folder.to_vec(), had);
        }
        let entries = all.into_iter().map(|(path, (was, now))| Entry {
            path: Bytes(path),
            was,
            now,
        });
        let folders = folders.into_iter().map(|(path, had)| Folder {
            path: Bytes(path),
            had,
        });
        Ok((entries.collect(), folders.collect()))
    }

    /// Moves the owner's files out and the new ones in. Input: whether the time for it is over,
    /// asked before each. Output: done, or why it stopped part way, which [`Self::undo`] takes back.
    pub(super) fn switch(&self, over: impl Fn() -> bool) -> Result<(), &'static str> {
        let in_time = || match over() {
            true => Err(UNWRITTEN),
            false => Ok(()),
        };
        let mut taken = BTreeSet::new();
        let mut emptied = BTreeSet::new();
        for entry in self.list.entries.iter().rev() {
            let path = entry.path.0.as_slice();
            if entry.now == Now::Nothing {
                in_time()?;
                match &entry.was {
                    Was::Thing(_, mark) => self.aside(path, *mark, &mut taken)?,
                    Was::Folder(_) => drop(self.project.remove_empty(path)),
                    Was::Nothing => {}
                }
                emptied.extend(folders_of(path));
                at("aside");
            }
        }
        for folder in emptied.iter().rev() {
            let _ = self.project.remove_empty(folder);
        }
        let modes: BTreeMap<&[u8], u32> = self
            .list
            .folders
            .iter()
            .filter_map(|folder| Some((folder.path.0.as_slice(), folder.had.as_ref()?.1)))
            .collect();
        for entry in &self.list.entries {
            let path = entry.path.0.as_slice();
            if entry.now == Now::Nothing {
                continue;
            }
            in_time()?;
            match &entry.was {
                Was::Thing(_, mark) => self.aside(path, *mark, &mut taken)?,
                Was::Folder(_) if matches!(entry.now, Now::Thing(_)) => {
                    match self.project.remove_empty(path) {
                        Err(error) if error.kind() != ErrorKind::NotFound => {
                            return Err(stage_error(&error));
                        }
                        _ => {}
                    }
                }
                Was::Folder(_) | Was::Nothing => {}
            }
            at("between");
            let folder = match entry.now {
                Now::Folder => Some(path),
                _ => folders_of(path).last(),
            };
            let placed = folder
                .map_or(Ok(()), |folder| {
                    self.project.make(folder, |path| modes.get(path).copied())
                })
                .map_err(|error| stage_error(&error));
            placed?;
            if let Now::Thing(ours) = entry.now {
                self.placed(path, ours)?;
            }
            at("placed");
        }
        Ok(())
    }

    /// Moves one file git wrote into the project when it is the one the list names, and checks
    /// that it is what stands there then, written to by the owner since or not.
    fn placed(&self, path: &[u8], ours: Mark) -> Result<(), &'static str> {
        let staged = self.staged(path);
        let failed = |error: io::Error| stage_error(&error);
        if self.project.stood(&staged).map_err(failed)? != Stood::Thing(ours) {
            return Err(NEW_CHANGED);
        }
        let moved = self.project.rename(&staged, &self.project, path);
        moved.map_err(failed)?;
        match self.project.stood(path).map_err(failed)? {
            Stood::Thing(found) if found.one_file(&ours) => Ok(()),
            _ => Err(CHANGED),
        }
    }

    /// Moves one file of the owner's out, and checks that it is the one git looked at. A
    /// file already out under another spelling of its name is done.
    fn aside(
        &self,
        path: &[u8],
        mark: Mark,
        taken: &mut BTreeSet<Mark>,
    ) -> Result<(), &'static str> {
        let older = self.work("older", path);
        match self.moved(&self.project, path, &older) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound && taken.contains(&mark) => {
                return Ok(());
            }
            Err(error) => return Err(stage_error(&error)),
        }
        taken.insert(mark);
        match self.git.stood(&older) {
            Ok(Stood::Thing(found)) if found == mark => Ok(()),
            _ => Err(CHANGED),
        }
    }

    /// Renames something into the change's own folder, whose folders are made.
    fn moved(&self, from: &Below, path: &[u8], to: &[u8]) -> io::Result<()> {
        let folder = folders_of(to).last().ok_or(ErrorKind::InvalidInput)?;
        self.git.make(folder, |_| Some(0o700))?;
        from.rename(path, &self.git, to)
    }

    /// Moves something of the owner's to the kept folder, under its own path there.
    fn keep(&self, from: &Below, at: &[u8], path: &[u8]) -> io::Result<()> {
        let mut tried = self.moved(from, at, &self.work("kept", path));
        for number in 2..KEPT_NAMES_MAX {
            match &tried {
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::AlreadyExists | ErrorKind::NotADirectory
                    ) => {}
                _ => break,
            }
            let part = format!("kept/{number}");
            tried = self.moved(from, at, &self.work(&part, path));
        }
        tried
    }

    /// The paths whose older file still waits in the change's folder, which is what says that
    /// a path is not put back yet: a file goes out of it and back by one rename each. Input:
    /// told each path that could not be looked at.
    fn waiting(&self, mut unread: impl FnMut(&[u8], io::Error)) -> BTreeSet<&[u8]> {
        let mut waiting = BTreeSet::new();
        for entry in &self.list.entries {
            let path = entry.path.0.as_slice();
            if !matches!(entry.was, Was::Thing(..)) {
                continue;
            }
            match self.git.stood(&self.work("older", path)) {
                Ok(Stood::Nothing) => {}
                Ok(_) => drop(waiting.insert(path)),
                Err(error) => unread(path, error),
            }
        }
        waiting
    }

    /// Takes the new files out again and puts the owner's back under their own names. What
    /// the owner saved meanwhile is moved to the kept folder, never removed or written over.
    /// Once the index lock is no longer the change's own the owner has worked on since, so
    /// newer files stay and the older ones go to the kept folder. Only a file the change put
    /// in, or one in the place of an older file that still waits, is ever moved: any other is
    /// the owner's, however old the list is. Every step finds out from the disk whether it is
    /// still to do. Output: the paths whose step failed, or the error of a lock that cannot be
    /// looked at, with nothing moved.
    pub(super) fn undo(&self) -> io::Result<BTreeSet<Vec<u8>>> {
        let newer_stay = !self.lock_ours()?;
        let mut unsettled = BTreeSet::new();
        let mut note = |path: &[u8], done: io::Result<()>| {
            if let Err(error) = done {
                eprintln!("agents_put_back_failed {}", error.kind());
                unsettled.insert(path.to_vec());
            }
        };
        let waiting = self.waiting(|path, error| note(path, Err(error)));
        let needed: BTreeSet<&[u8]> = waiting.iter().flat_map(|path| folders_of(path)).collect();
        let files = self.list.entries.iter();
        let files = files.filter(|entry| matches!(entry.was, Was::Thing(..)));
        let had_files: BTreeSet<&[u8]> =
            files.flat_map(|entry| folders_of(&entry.path.0)).collect();
        for entry in self.list.entries.iter().rev() {
            let path = entry.path.0.as_slice();
            let waits = waiting.contains(path);
            note(path, self.taken_out(entry, waits, newer_stay));
            at("undoing");
        }
        for folder in self.list.folders.iter().rev() {
            let path = folder.path.0.as_slice();
            if folder.had.is_none() || needed.contains(path) {
                note(path, self.folder_out(folder));
            }
        }
        for folder in &self.list.folders {
            let path = folder.path.0.as_slice();
            if let Some((name, mode)) = &folder.had
                && needed.contains(path)
            {
                note(path, self.folder_back(path, &name.0, *mode, newer_stay));
            }
        }
        for entry in &self.list.entries {
            let path = entry.path.0.as_slice();
            match &entry.was {
                Was::Folder(mode) if needed.contains(path) || !had_files.contains(path) => {
                    let leaf = path.rsplit(|byte| *byte == b'/').next().unwrap_or(path);
                    let stays = newer_stay || !needed.contains(path);
                    note(path, self.folder_back(path, leaf, *mode, stays));
                }
                Was::Thing(name, _) if waiting.contains(path) => {
                    note(path, self.back(entry, &name.0, newer_stay));
                }
                Was::Thing(..) | Was::Folder(_) | Was::Nothing => {}
            }
            at("undoing");
        }
        Ok(unsettled)
    }

    /// Takes one new file out of the project. One the owner wrote to since is kept. Inputs:
    /// the entry, whether its older file still waits and whether newer files stay.
    fn taken_out(&self, entry: &Entry, waits: bool, newer_stay: bool) -> io::Result<()> {
        let path = entry.path.0.as_slice();
        let Now::Thing(ours) = entry.now else {
            if entry.now == Now::Folder && !matches!(entry.was, Was::Folder(_)) {
                let _ = self.project.remove_empty(path);
            }
            return Ok(());
        };
        let to_do = waits || !matches!(entry.was, Was::Thing(..));
        if let Stood::Thing(found) = self.project.stood(path)?
            && to_do
        {
            if found == ours {
                self.moved(&self.project, path, &self.work("out", path))?;
            } else if !newer_stay && (waits || found.one_file(&ours)) {
                self.keep(&self.project, path, path)?;
            }
        }
        Ok(())
    }

    /// Removes a folder the change made, or one that came back under another spelling.
    fn folder_out(&self, folder: &Folder) -> io::Result<()> {
        let path = folder.path.0.as_slice();
        if !matches!(self.project.stood(path)?, Stood::Folder(_)) {
            return Ok(());
        }
        let stays = match &folder.had {
            None => false,
            Some((name, _)) => Names::default().real(&self.project, path)? == name.0,
        };
        if !stays {
            let _ = self.project.remove_empty(path);
        }
        Ok(())
    }

    /// Makes a folder the owner had again. A file that stands there is kept.
    fn folder_back(&self, path: &[u8], name: &[u8], mode: u32, newer_stay: bool) -> io::Result<()> {
        match self.project.stood(path)? {
            Stood::Folder(_) => return Ok(()),
            Stood::Thing(_) if newer_stay => return Ok(()),
            Stood::Thing(_) => self.keep(&self.project, path, path)?,
            Stood::Nothing => {}
        }
        let own = beside(path, name);
        self.project
            .make(&own, |made| (made == own).then_some(mode))
    }

    /// Whether a new file of the change's own still stands at a path or in the place of a
    /// folder it is in.
    fn ours_in_place(&self, path: &[u8]) -> io::Result<bool> {
        for entry in &self.list.entries {
            let at = entry.path.0.as_slice();
            if let Now::Thing(ours) = entry.now
                && (at == path || folders_of(path).any(|folder| folder == at))
                && self.project.stood(at)? == Stood::Thing(ours)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Puts one older file that waits back at its own name. It goes on waiting while the
    /// change's own new file cannot be taken out of its place.
    fn back(&self, entry: &Entry, name: &[u8], newer_stay: bool) -> io::Result<()> {
        let path = entry.path.0.as_slice();
        let (older, own) = (self.work("older", path), beside(path, name));
        let blocked = match self.git.rename(&older, &self.project, &own) {
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::AlreadyExists | ErrorKind::NotADirectory
                ) =>
            {
                error
            }
            done => return done,
        };
        if self.ours_in_place(path)? {
            return Err(blocked);
        }
        if newer_stay {
            if self.same_bytes(&older, &own)? {
                return self.git.remove_own(&older);
            }
            return self.keep(&self.git, &older, path);
        }
        if blocked.kind() == ErrorKind::NotADirectory {
            return Err(blocked);
        }
        self.keep(&self.project, &own, path)?;
        self.git.rename(&older, &self.project, &own)
    }

    fn same_bytes(&self, older: &[u8], own: &[u8]) -> io::Result<bool> {
        if let Some(target) = self.git.link(older)? {
            return Ok(self.project.link(own)? == Some(target));
        }
        match (self.git.file(older)?, self.project.file(own)?) {
            (Some(one), Some(other)) => same_files(one, other),
            _ => Ok(false),
        }
    }

    /// The change's folder of a name when it holds anything, from the project's folder.
    fn place(&self, part: &str) -> io::Result<Option<PathBuf>> {
        if self.git.names(&self.work(part, b""))?.is_empty() {
            return Ok(None);
        }
        let work = work_name(&self.list.name);
        Ok(Some(Path::new(".git").join(work).join(part)))
    }

    /// Whether the project's index lock is the one this change made. Output: the answer, or
    /// the error of a lock that cannot be looked at.
    pub(super) fn lock_ours(&self) -> io::Result<bool> {
        let lock = self.list.lock;
        lock.map_or(Ok(false), |lock| lock.stands(&self.git, &self.list.name))
    }

    /// Whether the project's index lock is the change's own and can take the place of the
    /// index, as [`Lock::is_whole`] says.
    pub(super) fn lock_whole(&self) -> io::Result<bool> {
        let lock = self.list.lock;
        lock.map_or(Ok(false), |lock| lock.is_whole(&self.git, &self.list.name))
    }

    /// Whether the change can have moved its branch, from what it left on the disk. The next
    /// index is written after the last file is switched and before the branch moves, so a
    /// lock without it says no, but not in a list that says the index was whole. A list that
    /// does not say how far the change is says yes only with that index there and no file taken
    /// back. Output: the answer, or the error of
    /// anything it depends on that cannot be read.
    pub(super) fn may_have_moved(&self) -> io::Result<bool> {
        let lock = match self.list.lock {
            None => return Ok(true),
            Some(Lock::Next) => return Ok(false),
            Some(lock) => lock,
        };
        let ours = self.lock_ours()?;
        let ready = self.list.stage == Stage::Ready;
        if !ready && ours && !holds_next(&self.git, &next_index(&self.list.name))? {
            return Ok(false);
        }
        if self.list.stage != Stage::Open || lock.is_the_index(&self.git)? {
            return Ok(true);
        }
        if !ours || self.place("out")?.is_some() {
            return Ok(false);
        }
        let mut unread = Ok(());
        let waiting = self.waiting(|_, error| unread = Err(error));
        unread?;
        let mut entries = self.list.entries.iter();
        Ok(entries.all(|entry| {
            !matches!(entry.was, Was::Thing(..)) || waiting.contains(entry.path.0.as_slice())
        }))
    }

    /// Puts the lock in place of the owner's index when it is whole ([`Self::lock_whole`]).
    /// Output: whether the project's index is the change's now, true for a change that has
    /// none, or the error of a lock or index that cannot be looked at or put in place, with the
    /// lock where it was.
    pub(super) fn install(&self) -> io::Result<bool> {
        let Some(lock) = self.list.lock else {
            return Ok(true);
        };
        if self.lock_whole()? {
            match self.git.replace(LOCK, b"index") {
                Err(error) if error.kind() != ErrorKind::NotFound => {
                    eprintln!("agents_index_write_failed {}", error.kind());
                    return Err(error);
                }
                _ => {}
            }
        }
        lock.is_the_index(&self.git)
    }

    /// Whether the project's index holds a path of the change in another way than its commit
    /// does. One that cannot be read counts as such.
    pub(super) fn index_differs(&self, git: &Git<'_>) -> bool {
        let Some(new) = &self.list.new else {
            return false;
        };
        let commit = new.clone();
        let Ok(names) = git.output(&Verb::StagedNames { commit }) else {
            return true;
        };
        let names: BTreeSet<&[u8]> = names.split(|byte| *byte == 0).collect();
        let mut entries = self.list.entries.iter();
        entries.any(|entry| names.contains(entry.path.0.as_slice()))
    }

    /// A file git made for the branch, none unless it holds the change's commit.
    fn branch_file(&self, name: &str) -> io::Result<Option<File>> {
        let (Some(mut file), Some(new)) = (self.git.file(name.as_bytes())?, &self.list.new) else {
            return Ok(None);
        };
        let mut text = Vec::new();
        file.by_ref().take(128).read_to_end(&mut text)?;
        Ok((text.trim_ascii_end() == new.as_bytes()).then_some(file))
    }

    /// Whether the change's branch is seen not to be there. Output: whether it is absent, or
    /// the error when its file or the packed branches cannot be looked at.
    pub(super) fn no_branch(&self) -> io::Result<bool> {
        self.git.file(b"packed-refs")?;
        let name = format!("refs/heads/{}", self.list.branch);
        Ok(self.git.file(name.as_bytes())?.is_none())
    }

    /// Removes a lock on HEAD that looks like the one the change's git left when it was ended
    /// with the host while it moved the branch, since no git can commit while it is there. It
    /// is empty, as git makes it, and was made within [`ONE_MOVE`] of the branch's own lock,
    /// which holds the change's commit or has become the branch. A lock another git made
    /// within that time looks the same and is removed too, whether that git still runs or
    /// not. Only for a change a stopped host left. Output: done, or the error of a file that
    /// cannot be looked at or removed.
    pub(super) fn unlock_head(&self) -> io::Result<()> {
        let Some(head) = self.git.file(HEAD_LOCK)? else {
            return Ok(());
        };
        let branch = format!("refs/heads/{}", self.list.branch);
        let moved = match self.branch_file(&format!("{branch}.lock"))? {
            None => self.branch_file(&branch)?,
            locked => locked,
        };
        let (head, Some(moved)) = (head.metadata()?, moved) else {
            return Ok(());
        };
        let (Ok(made), Ok(moved)) = (head.created(), moved.metadata()?.created()) else {
            return Ok(());
        };
        let apart = made
            .duration_since(moved)
            .unwrap_or_else(|before| before.duration());
        if head.len() == 0 && apart <= ONE_MOVE {
            return self.unlinked(HEAD_LOCK);
        }
        Ok(())
    }

    /// Removes the locks the change left: its own index lock and a branch lock that holds
    /// its commit. Output: done, or the error when one stays or cannot be looked at.
    pub(super) fn unlock(&self) -> io::Result<()> {
        let index = match self.lock_ours() {
            Ok(true) => self.unlinked(LOCK),
            Ok(false) => Ok(()),
            Err(error) => Err(error),
        };
        let lock = format!("refs/heads/{}.lock", self.list.branch);
        if self.branch_file(&lock)?.is_some() {
            self.unlinked(lock.as_bytes())?;
        }
        index
    }

    /// Removes a lock, done when it is gone already.
    fn unlinked(&self, lock: &[u8]) -> io::Result<()> {
        match self.git.remove_own(lock) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            removed => removed,
        }
    }

    /// Removes one file from a folder of the change's own when it is the one the list names.
    /// Anything else there is the owner's and goes to the kept folder.
    fn cleared(&self, part: &str, path: &[u8], known: Mark) -> io::Result<()> {
        let at = self.work(part, path);
        match self.git.stood(&at)? {
            Stood::Nothing => Ok(()),
            Stood::Thing(found) if found == known => self.git.remove_own(&at),
            Stood::Thing(_) | Stood::Folder(_) => self.keep(&self.git, &at, path),
        }
    }

    /// Removes what the change made for itself, the lock an earlier version made under a name of
    /// its own and a stopped look at the disk included, and of the files in its folders only the
    /// agent's as they were put in and, once the change is done, the older ones as git has
    /// them. All else is the owner's: it is moved to the kept folder, or stays where it is
    /// when that fails. Inputs: the paths not settled yet and whether the change is done.
    /// Output: what is left.
    pub(super) fn sweep(&self, mut unsettled: BTreeSet<Vec<u8>>, done: bool) -> Left {
        let lease = lease_name(&self.list.name);
        for own in [format!("{lease}.lock"), probe(&self.list.name)] {
            let _ = self.git.remove_own(own.as_bytes());
        }
        for entry in &self.list.entries {
            let path = entry.path.0.as_slice();
            let new = match entry.now {
                Now::Thing(ours) => self.cleared("out", path, ours),
                Now::Folder | Now::Nothing => Ok(()),
            };
            let older = match &entry.was {
                Was::Thing(_, mark) if done => self.cleared("older", path, *mark),
                _ => Ok(()),
            };
            for error in [new, older].into_iter().filter_map(Result::err) {
                eprintln!("agents_keep_failed {}", error.kind());
                unsettled.insert(path.to_vec());
            }
        }
        for part in ["older", "out"] {
            self.git.remove_empty_all(&self.work(part, b""));
        }
        let admin = format!("worktrees/{lease}").into_bytes();
        let staged = self.staging_folder().into_bytes();
        for (below, folder) in [(&self.git, admin), (&self.project, staged)] {
            if let Err(error) = below.remove_all_own(&folder) {
                eprintln!("agents_landing_sweep_failed {}", error.kind());
            }
        }
        let _ = self.git.remove_empty(&self.work("kept", b""));
        let _ = self.git.remove_empty(work_name(&self.list.name).as_bytes());
        let mut unread = false;
        let mut place = |part: &str| {
            self.place(part).unwrap_or_else(|error| {
                eprintln!("agents_keep_failed {}", error.kind());
                unread = true;
                None
            })
        };
        let waiting = ["older", "out"]
            .into_iter()
            .filter_map(&mut place)
            .collect();
        let kept = place("kept");
        Left {
            unsettled,
            waiting,
            kept,
            unread,
        }
    }
}
