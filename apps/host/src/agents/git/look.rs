use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use kernel_storage::folder::{Below, Stood};
use landing::{Lease, Verb};

use super::super::entries;
use super::super::land::large::UNREAD;
use super::{FAILED, Git};

/// The looks that ended, for the next look at the same copy.
mod kept;
/// The names an index holds.
mod names;
/// What says how git takes the files of a copy.
mod taken_as;
/// The repositories in a copy that have no commit yet.
mod unborn;
pub(crate) use kept::Looks;

const INDEX: &[u8] = b"index";

/// What the name of a file an index leaves some of its entries to starts with.
const SHARED: &[u8] = b"sharedindex.";

/// The files beside the index that say how git reads a working copy.
const READ_WITH: [&[u8]; 3] = [b"HEAD", b"config.worktree", b"info/sparse-checkout"];

/// The most bytes the files of an index hold together, more than those of millions of files take.
const BYTES_MAX: u64 = 256 << 20;

/// The folder in a run's home that stands for the admin folder of a copy.
const FOLDER: &str = "look.git";

/// The first file made in that folder, which no run changes.
const COMMON: &str = "commondir";

/// The size and the time of a copy's own index, none for a copy without one.
pub(crate) type Stamp = Option<(u64, SystemTime)>;

/// A file of an admin folder.
#[derive(Clone)]
struct Part {
    name: Vec<u8>,
    bytes: Arc<Vec<u8>>,
    at: SystemTime,
}

impl Part {
    fn is_index(&self) -> bool {
        is_index(&self.name)
    }

    /// Writes it into a new file with the time it had, by which git knows which files may have changed
    /// in the moment they were staged in.
    fn into(&self, mut file: File) -> io::Result<()> {
        file.write_all(&self.bytes)?;
        file.set_modified(self.at)
    }
}

fn is_index(name: &[u8]) -> bool {
    name == INDEX || name.starts_with(SHARED)
}

/// The files of a folder that are named, those it does not have left out. Output: them, or the
/// failure, also when one is no plain file or they are too large together.
fn parts(folder: &Below, names: impl Iterator<Item = Vec<u8>>) -> io::Result<Vec<Part>> {
    let mut left = BYTES_MAX;
    let mut parts = Vec::new();
    for name in names {
        let Some(file) = folder.file(&name)? else {
            match folder.stood(&name)? {
                Stood::Nothing => continue,
                _ => return Err(ErrorKind::InvalidData.into()),
            }
        };
        let at = file.metadata()?.modified()?;
        let mut bytes = Vec::new();
        file.take(left + 1).read_to_end(&mut bytes)?;
        left = left
            .checked_sub(bytes.len() as u64)
            .ok_or(ErrorKind::FileTooLarge)?;
        let bytes = Arc::new(bytes);
        parts.push(Part { name, bytes, at });
    }
    Ok(parts)
}

/// The names of the files of an index in a folder.
fn index_names(folder: &Below) -> io::Result<impl Iterator<Item = Vec<u8>> + use<>> {
    let names = folder.names(b"")?.into_iter();
    Ok(names.map(|(name, _)| name).filter(|name| is_index(name)))
}

/// The index that the reads of an agent's copy stage in. It begins as the copy's own, is given to
/// each run in that run's home, and is gone with the git it is read with, so the copy's own index
/// stays as the agent left it.
pub(super) struct Look {
    /// The admin folder of the copy.
    of: PathBuf,
    /// The files as they were in it when the look began.
    own: Vec<Part>,
    parts: Vec<Part>,
    /// The folders whose repositories had no commit yet, so that their files are staged as any others.
    unborn: BTreeSet<Vec<u8>>,
    /// When it began, and what tells its copy's own index, how that is read and what said for the whole
    /// copy how git takes its files, in one number, none where these cannot be told.
    began: SystemTime,
    number: Option<u64>,
    /// The ended look this one goes on from, none for one that began with the copy's own index.
    from: Option<Arc<kept::Kept>>,
}

impl Look {
    fn begun(gitdir: &Path) -> io::Result<Self> {
        let folder = Below::open(gitdir)?;
        let read_with = READ_WITH.iter().map(|name| name.to_vec());
        let own = parts(&folder, read_with.chain(index_names(&folder)?))?;
        Ok(Self {
            of: gitdir.to_owned(),
            parts: own.clone(),
            own,
            unborn: BTreeSet::new(),
            began: SystemTime::now(),
            number: None,
            from: None,
        })
    }

    /// The size and the time of the copy's own index as the look began.
    fn stamp(&self) -> Stamp {
        let own = self.own.iter().find(|part| part.name == INDEX);
        own.map(|own| (own.bytes.len() as u64, own.at))
    }

    /// Writes files into a run's home. Inputs: the files, the home and the project's folder. Output:
    /// the folder that is the admin folder for the run.
    fn given(parts: &[Part], home: &Path, root: &Path) -> io::Result<PathBuf> {
        let made = home.join(FOLDER);
        fs::create_dir(&made)?;
        let common = [root.join(".git").as_os_str().as_bytes(), b"\n"].concat();
        fs::write(made.join(COMMON), common)?;
        fs::create_dir(made.join("info"))?;
        let folder = Below::open(&made)?;
        for part in parts {
            part.into(folder.create(&part.name)?)?;
        }
        Ok(made)
    }

    /// Goes on with the index as a run left it in its home. Its time is no later than the run, so that
    /// a file that changed after the run read it, in the second it was written in, is read again: git
    /// tells times apart by the second, and a file from before that of its index by its size and time.
    fn staged(&mut self, home: &Path) -> io::Result<()> {
        let folder = home.join(FOLDER);
        let began = fs::symlink_metadata(folder.join(COMMON))?.modified()?;
        let folder = Below::open(&folder)?;
        let mut staged = parts(&folder, index_names(&folder)?)?;
        for part in &mut staged {
            let same = |had: &&Part| had.name == part.name && had.bytes == part.bytes;
            if let Some(had) = self.parts.iter().find(same) {
                part.bytes = Arc::clone(&had.bytes);
            }
            if part.name == INDEX {
                part.at = part.at.min(began);
            }
        }
        self.parts.retain(|part| !part.is_index());
        self.parts.extend(staged);
        Ok(())
    }

    /// Puts the index in the place of the copy's own, under the lock git takes for that.
    fn placed(&self) -> io::Result<()> {
        const LOCK: &[u8] = b"index.lock";
        let folder = Below::open(&self.of)?;
        let shared = |part: &&Part| part.name.starts_with(SHARED);
        for part in self.parts.iter().filter(shared) {
            match folder.create(&part.name) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                made => part.into(made?)?,
            }
        }
        let Some(own) = self.parts.iter().find(|part| part.name == INDEX) else {
            return Ok(());
        };
        let lock = folder.create(LOCK)?;
        let placed = own.into(lock).and_then(|()| folder.replace(LOCK, INDEX));
        placed.inspect_err(|_| {
            let _ = folder.remove_own(LOCK);
        })
    }
}

/// The lease of a verb that reads a working copy or stages it.
fn lease_of(verb: &mut Verb) -> Option<&mut Lease> {
    match verb {
        Verb::StageAll { lease, .. }
        | Verb::Untracked { lease }
        | Verb::IndexInfo { lease }
        | Verb::WriteTree { lease }
        | Verb::Gone { lease }
        | Verb::Ignored { lease } => Some(lease),
        _ => None,
    }
}

impl Git<'_> {
    /// Whether an admin folder is the one of an agent's copy.
    pub(super) fn is_of_agent(&self, gitdir: &Path) -> bool {
        let name = gitdir.file_name().and_then(OsStr::to_str);
        gitdir.parent() == Some(&self.root.join(".git/worktrees"))
            && name.is_some_and(entries::is_agent)
    }

    /// Begins a look with the copy's own index, unless one of that copy goes on. Input: the admin
    /// folder of the copy. Output: whether one began, or the failure, with [`Git::locked`] set while
    /// another git holds that index.
    fn look_begun(&self, gitdir: &Path) -> Result<bool, &'static str> {
        let mut look = self.look.borrow_mut();
        if look.as_ref().is_some_and(|look| look.of == gitdir) {
            return Ok(false);
        }
        let lock = fs::symlink_metadata(gitdir.join("index.lock"));
        if !lock.is_err_and(|error| error.kind() == ErrorKind::NotFound) {
            self.locked.set(true);
            return Err(FAILED);
        }
        *look = Some(Look::begun(gitdir).map_err(|error| unread(&error))?);
        Ok(true)
    }

    /// Has a verb that reads or stages an agent's copy work on the index of the look, which begins
    /// with the first of them. Inputs: the verb and the run's home. Output: the verb as it is run, or
    /// the failure as [`Git::look_begun`] gives it.
    pub(super) fn looking(&self, mut verb: Verb, home: &Path) -> Result<Verb, &'static str> {
        let lease = lease_of(&mut verb).filter(|lease| self.is_of_agent(&lease.gitdir));
        let Some(lease) = lease else {
            return Ok(verb);
        };
        self.look_begun(&lease.gitdir)?;
        let look = self.look.borrow();
        let look = look.as_ref().expect("a look has begun");
        lease.gitdir = Look::given(&look.parts, home, self.root).map_err(|error| {
            eprintln!("{FAILED} look {}", error.kind());
            FAILED
        })?;
        Ok(verb)
    }

    /// Keeps what a run staged for the runs of the look after it. Inputs: the run's home and whether
    /// it staged anything.
    pub(super) fn looked(&self, home: &Path, staged: bool) -> Result<(), &'static str> {
        match self.look.borrow_mut().as_mut() {
            Some(look) if staged => look.staged(home).map_err(|error| unread(&error)),
            _ => Ok(()),
        }
    }

    /// Puts what the look staged into the copy's own index, for a change of the copy's files that
    /// begins with it, and ends the look. Input: the lease of the copy. Output: done, or the failure,
    /// with [`Git::locked`] set when another git holds that index.
    pub(crate) fn place_index(&self, lease: &Lease) -> Result<(), &'static str> {
        let look = self.look.take().filter(|look| look.of == lease.gitdir);
        let look = look.expect("the copy was staged first");
        look.placed().map_err(|error| {
            self.locked.set(error.kind() == ErrorKind::AlreadyExists);
            eprintln!("{FAILED} index {}", error.kind());
            FAILED
        })
    }

    /// Whether the index of the look may hold something, told from its bytes alone. Yes without one,
    /// and for one that leaves some of its entries to another file. Input: what looks for it.
    pub(crate) fn index_may_hold(&self, found: impl FnOnce(&[u8]) -> bool) -> bool {
        let look = self.look.borrow();
        let parts = look.iter().flat_map(|look| &look.parts);
        let index: Vec<&Part> = parts.filter(|part| part.is_index()).collect();
        match index[..] {
            [own] if own.name == INDEX => found(&own.bytes),
            _ => true,
        }
    }

    /// The size and the time the copy's own index had when the look began, none without a look.
    pub(crate) fn index_stamp(&self) -> Option<Stamp> {
        self.look.borrow().as_ref().map(Look::stamp)
    }
}

/// The code of an index that cannot be read, logged with why.
fn unread(error: &io::Error) -> &'static str {
    eprintln!("{UNREAD} index {}", error.kind());
    UNREAD
}

#[cfg(test)]
#[path = "look_tests.rs"]
mod tests;
