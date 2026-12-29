use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};

use landing::Verb;
use landing::diff::{RawChange, Status};

use super::super::git::Git;
use super::below::{Below, Mark, Names, Stood, beside, folders_of};
use super::in_the_way::{IN_THE_WAY, SUBMODULE};
use super::list::{Bytes, Entry, Folder, List, Now, Same, Was};
use super::steps::at;

/// The refusal when a file changed between the look at it and its turn.
pub(super) const CHANGED: &str = "agents_your_files_changed";

/// The refusal when the disk or a folder does not take a file.
pub(super) const UNWRITTEN: &str = "agents_landing_write_failed";

const FOLDER_UNSAFE: &str = "agents_project_folder_unsafe";
const LOCK: &[u8] = b"index.lock";
const KEPT_NAMES_MAX: usize = 100;

/// What a finished or undone change left of the owner's files.
pub(super) struct Left {
    /// The paths of the list that are not settled yet.
    pub(super) unsettled: BTreeSet<Vec<u8>>,
    /// Whether something newer of the owner's was moved to the kept folder.
    pub(super) kept: bool,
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

impl Left {
    /// Whether every file of the owner's is in its place or the kept folder.
    pub(super) fn whole(&self) -> bool {
        self.unsettled.is_empty()
    }
}

/// The name of the folder a change's private index is in.
pub(crate) fn lease_name(name: &str) -> String {
    format!("crazyagent-owner-{name}")
}

/// The name of a change's folder under the project's git folder.
fn work_name(name: &str) -> String {
    format!("crazyagent-kept-{name}")
}

/// The folder a change's kept files are in, from the project's folder.
pub(super) fn place(list: &List, left: &Left) -> PathBuf {
    let part = if left.whole() { "kept" } else { "older" };
    Path::new(".git").join(work_name(&list.name)).join(part)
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
    /// removed. Inputs: the git, the raw records and what stood there.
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
                None => self.was(&mut names, &path).map_err(|_| IN_THE_WAY)?,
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

    /// Moves the owner's files out and the new ones in. Output: done, or why it stopped part
    /// way, which [`Self::undo`] takes back.
    pub(super) fn switch(&self) -> Result<(), &'static str> {
        let mut taken = BTreeSet::new();
        let mut emptied = BTreeSet::new();
        for entry in self.list.entries.iter().rev() {
            let path = entry.path.0.as_slice();
            if entry.now == Now::Nothing {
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
                .and_then(|()| match entry.now {
                    Now::Thing(_) => self.project.rename(&self.staged(path), &self.project, path),
                    _ => Ok(()),
                });
            placed.map_err(|error| stage_error(&error))?;
            at("placed");
        }
        Ok(())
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
    /// still to do. Output: what is left, with the paths of the steps that failed.
    pub(super) fn undo(&self) -> Left {
        let newer_stay = !self.lock_ours();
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
        Left {
            unsettled,
            kept: self.holds("kept"),
        }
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
        let out = self.work("out", path);
        let to_do = waits || !matches!(entry.was, Was::Thing(..));
        if let Stood::Thing(found) = self.project.stood(path)?
            && to_do
        {
            if found == ours {
                self.moved(&self.project, path, &out)?;
            } else if !newer_stay && (waits || found.one_file(&ours)) {
                self.keep(&self.project, path, path)?;
            }
        }
        match self.git.stood(&out)? {
            Stood::Thing(found) if found != ours => self.keep(&self.git, &out, path),
            _ => Ok(()),
        }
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
        if let (Now::Thing(ours), Stood::Thing(found)) = (entry.now, self.project.stood(&own)?)
            && ours == found
        {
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
        let (Some(one), Some(other)) = (self.git.file(older)?, self.project.file(own)?) else {
            return Ok(false);
        };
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

    /// Keeps every older file that was written to after it was moved out, once the change is
    /// done. Output: whether each is there, and whether there was one.
    pub(super) fn done(&self) -> Left {
        let mut unsettled = BTreeSet::new();
        for entry in &self.list.entries {
            let Was::Thing(_, mark) = &entry.was else {
                continue;
            };
            let older = self.work("older", &entry.path.0);
            if let Ok(Stood::Thing(found)) = self.git.stood(&older)
                && found != *mark
                && let Err(error) = self.keep(&self.git, &older, &entry.path.0)
            {
                eprintln!("agents_keep_failed {}", error.kind());
                unsettled.insert(entry.path.0.clone());
            }
        }
        Left {
            unsettled,
            kept: self.holds("kept"),
        }
    }

    fn holds(&self, part: &str) -> bool {
        let names = self.git.names(&self.work(part, b""));
        names.is_ok_and(|names| !names.is_empty())
    }

    /// Whether the project's index lock is the one this change made.
    pub(super) fn lock_ours(&self) -> bool {
        let found = self.git.file(LOCK).ok().flatten();
        let found = found.and_then(|lock| lock.metadata().ok());
        found.is_some_and(|found| Some(Same::of(&found)) == self.list.lock)
    }

    /// Puts the index in the lock in place of the owner's when the lock is the change's own.
    pub(super) fn install(&self) {
        if self.lock_ours()
            && let Err(error) = self.git.replace(LOCK, b"index")
        {
            eprintln!("agents_index_write_failed {}", error.kind());
        }
    }

    /// Removes the locks the change left: its own index lock and a branch lock that holds
    /// its commit.
    pub(super) fn unlock(&self) {
        if self.lock_ours() {
            let _ = self.git.remove_own(LOCK);
        }
        let Some(new) = &self.list.new else {
            return;
        };
        let lock = format!("refs/heads/{}.lock", self.list.branch).into_bytes();
        if let Ok(Some(file)) = self.git.file(&lock) {
            let mut text = String::new();
            let read = file.take(128).read_to_string(&mut text);
            if read.is_ok() && text.trim_end() == new {
                let _ = self.git.remove_own(&lock);
            }
        }
    }

    /// Removes the change's own folders, all but what is kept for the owner. Input: whether
    /// the older files are kept.
    pub(super) fn sweep(&self, keep_older: bool) {
        let lease = lease_name(&self.list.name);
        let _ = self.git.remove_own(format!("{lease}.lock").as_bytes());
        let mut own = vec![
            format!("worktrees/{lease}").into_bytes(),
            self.work("out", b""),
        ];
        if !keep_older {
            own.push(self.work("older", b""));
        }
        for folder in own {
            if let Err(error) = self.git.remove_all_own(&folder) {
                eprintln!("agents_landing_sweep_failed {}", error.kind());
            }
        }
        let staged = self
            .project
            .remove_all_own(self.staging_folder().as_bytes());
        if let Err(error) = staged {
            eprintln!("agents_landing_sweep_failed {}", error.kind());
        }
        let work = work_name(&self.list.name).into_bytes();
        let _ = self.git.remove_empty(&[&work[..], b"/kept"].concat());
        let _ = self.git.remove_empty(&work);
    }
}
