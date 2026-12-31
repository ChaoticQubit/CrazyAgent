//! The graphs the host keeps, one folder per project, and the copy an agent gets.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{FILE_BYTES_MAX, FILES, FOLDER, GRAPH};
use crate::layout::private_dirs;
use kernel_storage::folder::{Below, Stood};

/// The folder of every project's graph, under the host's own.
pub(super) const GRAPHS: &str = "graphs";

const BUILT: &str = "built";
const FAILED: &str = "failed";
/// The file that says the owner turned a project's graph off.
const OFF: &str = "off";
const NOTE_BYTES_MAX: u64 = 4096;

/// What one graph is built from; a build is due when any of it changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Basis {
    pub(super) tip: String,
    /// The digest of the folders the agents are kept out of.
    pub(super) hidden: String,
    /// The tool's file.
    pub(super) tool: String,
}

/// The digest of a list of folders. Input: the folders as saved. Output: it.
pub(super) fn digest(folders: &[String]) -> String {
    let mut hash = Sha256::new();
    for folder in folders {
        hash.update(folder.as_bytes());
        hash.update([0]);
    }
    format!("{:x}", hash.finalize())
}

/// How a build ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Ended {
    pub(super) basis: Basis,
    pub(super) at_ms: u64,
    /// Why there is no graph of this basis, none for a graph.
    pub(super) code: Option<String>,
}

/// Why a copy was not made, and whether some of it is still there.
#[derive(Debug)]
pub(super) struct Unplaced {
    pub(super) error: io::Error,
    pub(super) stays: bool,
}

impl From<io::Error> for Unplaced {
    fn from(error: io::Error) -> Self {
        Self {
            error,
            stays: false,
        }
    }
}

impl From<rustix::io::Errno> for Unplaced {
    fn from(error: rustix::io::Errno) -> Self {
        io::Error::from(error).into()
    }
}

const OPEN: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// What the tool makes beside the graph when an agent runs it: these names, and every one that
/// starts with [`LEFTOVER_START`].
const LEFTOVERS: [&[u8]; 8] = [
    b"cache",
    b"graph.html",
    b"manifest.json",
    b"cost.json",
    b"needs_update",
    b".graph.tmp.json",
    b".rebuild.lock",
    b".pending_changes",
];
const LEFTOVER_START: &[u8] = b".graphify_";

fn is_leftover(name: &[u8]) -> bool {
    LEFTOVERS.contains(&name) || name.starts_with(LEFTOVER_START)
}

/// Whether a name is a day, as `2026-12-30`, which the tool names a folder of its last graph by.
fn is_day(name: &[u8]) -> bool {
    let fits = |(at, byte): (usize, &u8)| match at {
        4 | 7 => *byte == b'-',
        _ => byte.is_ascii_digit(),
    };
    name.len() == 10 && name.iter().enumerate().all(fits)
}

/// How deep the tool's own folders go, and the most entries one start looks at.
const DEPTH_MAX: usize = 16;
const ENTRIES_MAX: usize = 20_000;

/// One project's folder of the graphs.
pub(super) struct Store(PathBuf);

impl Store {
    /// The folder of a project's graph. Inputs: the state root and the project's id. Output:
    /// it, or none for an id no project can have.
    pub(super) fn of(state_root: &Path, project: &str) -> Option<Self> {
        crazyagent_plugin_context::project_id(project).ok()?;
        Some(Self(state_root.join(GRAPHS).join(project)))
    }

    fn opened(&self) -> io::Result<Below> {
        private_dirs().recursive(true).create(&self.0)?;
        Below::open(&self.0)
    }

    /// Whether the folder holds a file the store makes, so it is not only a folder with a name a
    /// project could have.
    pub(super) fn is_made(&self) -> bool {
        let mut own = [OFF, BUILT, FAILED].into_iter().chain(FILES);
        own.any(|name| fs::symlink_metadata(self.0.join(name)).is_ok_and(|found| found.is_file()))
    }

    /// Whether the owner lets this project have a graph, which is the default.
    pub(super) fn is_on(&self) -> bool {
        fs::symlink_metadata(self.0.join(OFF))
            .is_err_and(|error| error.kind() == ErrorKind::NotFound)
    }

    /// Turns the project's graph on or off. Off removes the kept graph.
    pub(super) fn turn(&self, on: bool) -> io::Result<()> {
        let below = self.opened()?;
        let removed = |name: &str| match below.remove_own(name.as_bytes()) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
        if on {
            return removed(OFF);
        }
        match below.create(OFF.as_bytes()) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        [BUILT, FAILED]
            .into_iter()
            .chain(FILES)
            .try_for_each(removed)
    }

    fn note(&self, name: &str) -> Option<Ended> {
        let file = Below::open(&self.0).ok()?.file(name.as_bytes()).ok()??;
        let mut bytes = Vec::new();
        file.take(NOTE_BYTES_MAX).read_to_end(&mut bytes).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// The graph that is kept: what it was built from and when, or none.
    pub(super) fn built(&self) -> Option<Ended> {
        self.note(BUILT)
    }

    /// The last build that gave no graph, or none.
    pub(super) fn failed(&self) -> Option<Ended> {
        self.note(FAILED)
    }

    /// Records a build that gave no graph; the kept graph stays.
    pub(super) fn note_failure(&self, ended: &Ended) -> io::Result<()> {
        assert!(ended.code.is_some());
        put_note(&self.opened()?, FAILED, ended)
    }

    /// Forgets the last build that gave no graph. Output: whether there was one.
    pub(super) fn forget_failure(&self) -> bool {
        Below::open(&self.0).is_ok_and(|below| below.remove_own(FAILED.as_bytes()).is_ok())
    }

    /// Keeps the graph a build made in place of the last one. Its files are read as the plain
    /// files they are, through no link, and only their bytes are kept. Inputs: the folder the
    /// tool's folder is in and how the build ended. Output: whether there was a graph to keep.
    pub(super) fn keep(&self, from: &Path, ended: &Ended) -> io::Result<bool> {
        assert!(ended.code.is_none());
        let made = Below::open(from)?;
        let below = self.opened()?;
        for name in FILES {
            let path = format!("{FOLDER}/{name}");
            let next = format!("{name}.next");
            let _ = below.remove_own(next.as_bytes());
            let found = made.file(path.as_bytes())?;
            let length = found
                .as_ref()
                .map_or(Ok(0), |file| file.metadata().map(|of| of.len()))?;
            let Some(file) = found.filter(|_| (1..=FILE_BYTES_MAX).contains(&length)) else {
                if name == GRAPH {
                    return Ok(false);
                }
                let _ = below.remove_own(name.as_bytes());
                continue;
            };
            let mut kept = below.create(next.as_bytes())?;
            io::copy(&mut file.take(FILE_BYTES_MAX), &mut kept)?;
            if name == GRAPH {
                match below.remove_own(BUILT.as_bytes()) {
                    Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
            below.replace(next.as_bytes(), name.as_bytes())?;
        }
        put_note(&below, BUILT, ended)?;
        let _ = below.remove_own(FAILED.as_bytes());
        Ok(true)
    }

    /// Copies the kept graph into a worktree that [`has_room`] for it, beside whatever else is
    /// in its folder. A file or link of the folder's name is never followed or replaced, nor is
    /// anything by the name of one of the graph's files. Inputs: the worktree and the digest of
    /// the folders its agent is kept out of, which must be the graph's. Output: whether a copy
    /// was made. A copy cut short by an error or by a change of the kept graph is removed.
    pub(super) fn place(&self, worktree: &Path, hidden: &str) -> Result<bool, Unplaced> {
        let before = self.built().filter(|built| built.basis.hidden == hidden);
        if !self.is_on() || before.is_none() {
            return Ok(false);
        }
        let kept = Below::open(&self.0)?;
        let Some(graph) = kept.file(GRAPH.as_bytes())? else {
            return Ok(false);
        };
        let worktree = Below::open(worktree)?;
        if !has_room(&worktree)? {
            return Ok(false);
        }
        self.put(&kept, &graph, &worktree, before)
    }

    /// What [`Store::place`] does once it has seen that the worktree has room. Inputs: the kept
    /// folder, its graph, the open worktree and what the kept graph was built from. Output: as
    /// [`Store::place`].
    pub(super) fn put(
        &self,
        kept: &Below,
        graph: &File,
        worktree: &Below,
        before: Option<Ended>,
    ) -> Result<bool, Unplaced> {
        match rustix::fs::mkdirat(worktree, FOLDER, Mode::from_raw_mode(0o755)) {
            Err(rustix::io::Errno::EXIST) => {}
            made => made?,
        }
        let mut made = Vec::new();
        let filled = filled(kept, graph, worktree, &mut made).map(|()| self.built() == before);
        if matches!(filled, Ok(true)) {
            return Ok(true);
        }
        let gone = worktree
            .below(FOLDER.as_bytes())
            .and_then(|folder| folder.ok_or(ErrorKind::NotADirectory.into()))
            .and_then(|folder| {
                without_files(worktree, &folder, &|name| {
                    !made.iter().any(|ours: &&str| ours.as_bytes() == name)
                })
            });
        let stays = gone.is_err();
        match filled {
            Err(error) => Err(Unplaced { error, stays }),
            Ok(_) if stays => Err(Unplaced {
                error: ErrorKind::Other.into(),
                stays,
            }),
            Ok(_) => Ok(false),
        }
    }
}

/// Whether a graph can be put into a worktree: nothing has its folder's name, or a folder does
/// and holds nothing by the name of one of the graph's files. Input: the open worktree.
pub(super) fn has_room(worktree: &Below) -> io::Result<bool> {
    match worktree.stood(FOLDER.as_bytes())? {
        Stood::Nothing => return Ok(true),
        Stood::Thing(_) => return Ok(false),
        Stood::Folder(_) => {}
    }
    for name in FILES {
        if worktree.stood(format!("{FOLDER}/{name}").as_bytes())? != Stood::Nothing {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Copies the kept files into the graph's folder in a worktree. Inputs: the kept folder, its
/// graph, the open worktree and the list each file is put on once it is in the folder, whole or
/// not.
fn filled(
    kept: &Below,
    graph: &File,
    worktree: &impl std::os::fd::AsFd,
    made: &mut Vec<&'static str>,
) -> io::Result<()> {
    let folder = rustix::fs::openat(worktree, FOLDER, OPEN, Mode::empty())?;
    copied(graph, &folder, GRAPH, made)?;
    for name in FILES.into_iter().filter(|name| *name != GRAPH) {
        if let Some(file) = kept.file(name.as_bytes())? {
            copied(&file, &folder, name, made)?;
        }
    }
    Ok(())
}

/// Removes the graph's files and what the tool made beside them from their open folder in a
/// worktree, then the folder once it is empty. Nothing is reached but through the two open
/// folders, no link is followed and no folder is removed for a file. Inputs: the worktree, the
/// folder and which files stay, by their paths in it. Output: no other is there, or why one is,
/// which more than [`ENTRIES_MAX`] entries give too, each looked at counted whether it goes or
/// stays, with what was looked at by then gone.
pub(super) fn emptied(
    worktree: &Below,
    folder: &Below,
    stays: &dyn Fn(&[u8]) -> bool,
) -> io::Result<()> {
    let mut left = ENTRIES_MAX;
    for (name, _) in folder.names_up_to(b"", left + 1)? {
        looked(&mut left)?;
        if is_leftover(&name) {
            taken_out(folder, &name, &name, DEPTH_MAX, &mut left, stays)?;
        }
        if !is_day(&name) {
            continue;
        }
        let Some(day) = folder.below(&name)? else {
            continue;
        };
        for (inner, _) in day.names_up_to(b"", left + 1)? {
            looked(&mut left)?;
            if is_leftover(&inner) || FILES.iter().any(|file| file.as_bytes() == inner) {
                let path = [&name[..], b"/", &inner].concat();
                taken_out(&day, &inner, &path, DEPTH_MAX, &mut left, stays)?;
            }
        }
        emptied_out(folder, &name)?;
    }
    without_files(worktree, folder, stays)
}

/// Counts one more entry. Input: how many may still be looked at. Output: `QuotaExceeded` for
/// none.
fn looked(left: &mut usize) -> io::Result<()> {
    *left = left.checked_sub(1).ok_or(ErrorKind::QuotaExceeded)?;
    Ok(())
}

/// Removes what stands by a name in an open folder but the files that stay and the folders they
/// are in. Inputs: the folder, the name, its path in the graph's folder, how many folders deep it
/// may go, how many entries may still be looked at and which files stay. Output: done, or the
/// error, `QuotaExceeded` past a bound.
fn taken_out(
    folder: &Below,
    name: &[u8],
    path: &[u8],
    depth: usize,
    left: &mut usize,
    stays: &dyn Fn(&[u8]) -> bool,
) -> io::Result<()> {
    match folder.stood(name)? {
        Stood::Nothing => return Ok(()),
        Stood::Thing(_) if stays(path) => return Ok(()),
        Stood::Thing(_) => return folder.remove_own(name),
        Stood::Folder(_) => {}
    }
    let depth = depth.checked_sub(1).ok_or(ErrorKind::QuotaExceeded)?;
    let inside = folder.below(name)?.ok_or(ErrorKind::NotADirectory)?;
    for (inner, _) in inside.names_up_to(b"", *left + 1)? {
        looked(left)?;
        let path = [path, b"/", &inner].concat();
        taken_out(&inside, &inner, &path, depth, left, stays)?;
    }
    emptied_out(folder, name)
}

/// Removes the folder at a path unless something is still in it.
fn emptied_out(folder: &Below, path: &[u8]) -> io::Result<()> {
    match folder.remove_empty(path) {
        Err(error) if error.kind() != ErrorKind::DirectoryNotEmpty => Err(error),
        _ => Ok(()),
    }
}

/// [`emptied`] for the graph's files alone.
fn without_files(
    worktree: &Below,
    folder: &Below,
    stays: &dyn Fn(&[u8]) -> bool,
) -> io::Result<()> {
    let ours = || FILES.into_iter().filter(|name| !stays(name.as_bytes()));
    for name in ours() {
        match folder.stood(name.as_bytes())? {
            Stood::Nothing => {}
            Stood::Folder(_) => return Err(ErrorKind::IsADirectory.into()),
            Stood::Thing(_) => folder.remove_own(name.as_bytes())?,
        }
    }
    match worktree.remove_empty(FOLDER.as_bytes()) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) if error.kind() != ErrorKind::DirectoryNotEmpty => return Err(error),
        _ => {}
    }
    for name in ours() {
        if worktree.stood(format!("{FOLDER}/{name}").as_bytes())? != Stood::Nothing {
            return Err(ErrorKind::AlreadyExists.into());
        }
    }
    Ok(())
}

/// Puts a note in place through a new file renamed over the old one.
fn put_note(below: &Below, name: &str, ended: &Ended) -> io::Result<()> {
    let next = format!("{name}.next");
    let _ = below.remove_own(next.as_bytes());
    let mut file = below.create(next.as_bytes())?;
    file.write_all(&serde_json::to_vec(ended)?)?;
    file.sync_all()?;
    below.replace(next.as_bytes(), name.as_bytes())
}

/// Copies an open file to a new name in an open folder, sharing its blocks where the disk can.
/// The name goes on `made` once the file is there, also when the copy then fails.
fn copied(
    from: &File,
    folder: &impl std::os::fd::AsFd,
    name: &'static str,
    made: &mut Vec<&'static str>,
) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use rustix::fs::CloneFlags;
        if rustix::fs::fclonefileat(from, folder, name, CloneFlags::NOFOLLOW).is_ok() {
            made.push(name);
            return Ok(());
        }
    }
    written(from, folder, name, made)
}

/// The largest file written out in full while an agent starts.
pub(super) const WRITTEN_BYTES_MAX: u64 = 16 * 1024 * 1024;

/// Writes an open file out in full under a new name in an open folder. Inputs: the file, the
/// folder, the name and the list the name goes on once the file is there, also when the writing
/// then fails. Output: done, or why not, a file over [`WRITTEN_BYTES_MAX`] included.
pub(super) fn written(
    from: &File,
    folder: &impl std::os::fd::AsFd,
    name: &'static str,
    made: &mut Vec<&'static str>,
) -> io::Result<()> {
    if from.metadata()?.len() > WRITTEN_BYTES_MAX {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    const NEW: OFlags = OFlags::WRONLY
        .union(OFlags::CREATE)
        .union(OFlags::EXCL)
        .union(OFlags::NOFOLLOW)
        .union(OFlags::CLOEXEC);
    let mut to = File::from(rustix::fs::openat(
        folder,
        name,
        NEW,
        Mode::from_raw_mode(0o644),
    )?);
    made.push(name);
    io::copy(&mut from.take(WRITTEN_BYTES_MAX), &mut to).map(|_| ())
}
