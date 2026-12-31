use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, ErrorKind};
use std::ops::ControlFlow;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, RenameFlags, Stat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use super::steps::{Step, did, lacks};

const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const FILE: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

/// The most folders one walk holds open, one in the other.
const DEEPEST: usize = 64;

/// The names in a folder, each with whether it is a folder, a link not one.
pub(crate) type Listing = Vec<(Vec<u8>, bool)>;

/// What tells a file or link as it stood from any other of its disk and from itself after a
/// write. The number of its device is no part of it, since that is another one once the disk is
/// attached again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Mark {
    number: u64,
    size: u64,
    written: (i64, i64),
}

impl Mark {
    #[allow(clippy::unnecessary_cast)]
    fn of(found: &Stat) -> Self {
        Self {
            number: found.st_ino as u64,
            size: found.st_size as u64,
            written: (found.st_mtime as i64, found.st_mtime_nsec as i64),
        }
    }

    pub(crate) fn size(&self) -> u64 {
        self.size
    }

    /// Whether both are one file, written to since or not.
    pub(crate) fn one_file(&self, other: &Self) -> bool {
        self.number == other.number
    }
}

/// What stands at a path: a folder with its mode, or anything else with its mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stood {
    Nothing,
    Folder(u32),
    Thing(Mark),
}

/// An open folder and everything below it. Every path is relative to it, every part of a
/// path is opened from the one before, and no link is followed at any level, so nothing
/// outside the folder is read, written or moved.
pub(crate) struct Below(OwnedFd);

impl AsFd for Below {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

/// A path as the parts before its last one, and the last one, or an error for a path that
/// could name anything but an entry below.
fn split(path: &[u8]) -> io::Result<(&[u8], &[u8])> {
    let plain = |part: &[u8]| !matches!(part, b"" | b"." | b"..") && !part.contains(&0);
    if !path.split(|byte| *byte == b'/').all(plain) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let at = path.iter().rposition(|byte| *byte == b'/');
    Ok(at.map_or((b"".as_slice(), path), |at| (&path[..at], &path[at + 1..])))
}

/// The first `most` names of an open folder, fewer once the time is over. Output: them, and
/// whether they are all of them.
fn listed(folder: &OwnedFd, most: usize, over: &dyn Fn() -> bool) -> io::Result<(Listing, bool)> {
    let mut entries = Vec::new();
    for entry in Dir::read_from(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        did("entry");
        if entries.len() >= most || (entries.len() % 1024 == 1023 && over()) {
            return Ok((entries, false));
        }
        let kind = match entry.file_type() {
            FileType::Unknown => {
                let found = rustix::fs::statat(folder, name, AtFlags::SYMLINK_NOFOLLOW)?;
                FileType::from_raw_mode(found.st_mode)
            }
            kind => kind,
        };
        entries.push((name.to_vec(), kind == FileType::Directory));
    }
    Ok((entries, true))
}

/// Every folder a path is in, the outermost first.
pub(crate) fn folders_of(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    let ends = path.iter().enumerate().filter(|(_, byte)| **byte == b'/');
    ends.map(|(end, _)| &path[..end])
}

/// A path with its last part replaced.
pub(crate) fn beside(path: &[u8], leaf: &[u8]) -> Vec<u8> {
    let at = path.iter().rposition(|byte| *byte == b'/');
    [at.map_or(b"".as_slice(), |at| &path[..=at]), leaf].concat()
}

impl Below {
    /// Opens a folder that is no link itself. Input: its path. Output: it, or the error.
    pub(crate) fn open(folder: &Path) -> io::Result<Self> {
        did("open");
        Ok(Self(rustix::fs::open(folder, FOLDER, Mode::empty())?))
    }

    /// The folder at a path, the folder itself for an empty one. Output: it, or none when a
    /// part is absent or is no folder, a link included.
    fn folder(&self, path: &[u8]) -> io::Result<Option<OwnedFd>> {
        did("open");
        let mut at = rustix::fs::openat(&self.0, ".", FOLDER, Mode::empty())?;
        for part in path
            .split(|byte| *byte == b'/')
            .filter(|part| !part.is_empty())
        {
            if matches!(part, b"." | b"..") {
                return Err(ErrorKind::InvalidInput.into());
            }
            did("open");
            at = match rustix::fs::openat(&at, part, FOLDER, Mode::empty()) {
                Ok(next) => next,
                Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => return Ok(None),
                Err(error) => return Err(error.into()),
            };
        }
        Ok(Some(at))
    }

    /// The folder at a path, this one for an empty path, as one everything is reached below, none
    /// when there is none.
    pub(crate) fn below(&self, path: &[u8]) -> io::Result<Option<Self>> {
        if !path.is_empty() {
            split(path)?;
        }
        Ok(self.folder(path)?.map(Self))
    }

    /// What stands at a path, a link as itself.
    #[allow(clippy::useless_conversion)]
    pub(crate) fn stood(&self, path: &[u8]) -> io::Result<Stood> {
        let (parent, leaf) = split(path)?;
        let Some(parent) = self.folder(parent)? else {
            return Ok(Stood::Nothing);
        };
        match rustix::fs::statat(&parent, leaf, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(found) if FileType::from_raw_mode(found.st_mode) == FileType::Directory => {
                let mode = Mode::from_raw_mode(found.st_mode);
                Ok(Stood::Folder(u32::from(mode.bits())))
            }
            Ok(found) => Ok(Stood::Thing(Mark::of(&found))),
            Err(Errno::NOENT) => Ok(Stood::Nothing),
            Err(error) => Err(error.into()),
        }
    }

    /// When the file or link at a path, or what is known of it, last changed, in milliseconds
    /// since the epoch, zero when there is none.
    #[allow(clippy::unnecessary_cast)]
    pub(crate) fn changed_ms(&self, path: &[u8]) -> io::Result<u64> {
        let (parent, leaf) = split(path)?;
        let Some(parent) = self.folder(parent)? else {
            return Ok(0);
        };
        let found = match rustix::fs::statat(&parent, leaf, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => return Ok(0),
            found => found?,
        };
        let since = |seconds: i64, nanos: i64| {
            let millis = seconds
                .saturating_mul(1_000)
                .saturating_add(nanos / 1_000_000);
            u64::try_from(millis).unwrap_or_default()
        };
        Ok(since(found.st_ctime as i64, found.st_ctime_nsec as i64)
            .max(since(found.st_mtime as i64, found.st_mtime_nsec as i64)))
    }

    /// The names in the folder at a path with their file numbers, none for no folder.
    pub(crate) fn names(&self, path: &[u8]) -> io::Result<Vec<(Vec<u8>, u64)>> {
        let Some(folder) = self.folder(path)? else {
            return Ok(Vec::new());
        };
        let mut names = Vec::new();
        for entry in Dir::read_from(&folder)? {
            let entry = entry?;
            let name = entry.file_name().to_bytes();
            if !matches!(name, b"." | b"..") {
                did("entry");
                names.push((name.to_vec(), entry.ino()));
            }
        }
        Ok(names)
    }

    /// Goes through this folder and those below it, each opened from the one it is in, so that
    /// depth costs once. `look` is told each folder by its path with its listing, or why it has
    /// none, and names the folders to go into. Inputs: the entries that may still be listed,
    /// whether the time is over, and `look`. Output: whether all was listed, or what `look` ended with.
    pub(crate) fn walk<T>(
        &self,
        left: &mut usize,
        over: &dyn Fn() -> bool,
        mut look: impl FnMut(&[u8], io::Result<&[(Vec<u8>, bool)]>) -> ControlFlow<T, Vec<Vec<u8>>>,
    ) -> ControlFlow<T, bool> {
        let (mut all, mut path) = (true, Vec::new());
        let mut levels: Vec<(Self, Vec<Vec<u8>>, usize)> = Vec::new();
        let mut next = self.folder(b"");
        loop {
            let found = next.and_then(|folder| {
                let Some(folder) = folder else {
                    return Ok(None);
                };
                if over() {
                    return Ok(Some(None));
                }
                let (listing, whole) = listed(&folder, *left, over)?;
                Ok(Some(Some((Self(folder), listing, whole))))
            });
            match found {
                Ok(None) => {}
                Ok(Some(None)) => return ControlFlow::Continue(false),
                Ok(Some(Some((folder, listing, whole)))) => {
                    *left = left.saturating_sub(listing.len());
                    let into = look(&path, Ok(&listing))?;
                    if !whole {
                        return ControlFlow::Continue(false);
                    }
                    levels.push((folder, into, path.len()));
                }
                Err(error) => {
                    look(&path, Err(error))?;
                }
            }
            next = loop {
                let depth = levels.len();
                let Some((folder, names, length)) = levels.last_mut() else {
                    return ControlFlow::Continue(all);
                };
                path.truncate(*length);
                let Some(name) = names.pop() else {
                    levels.pop();
                    continue;
                };
                if depth == DEEPEST {
                    all = false;
                    continue;
                }
                if !path.is_empty() {
                    path.push(b'/');
                }
                path.extend_from_slice(&name);
                break folder.folder(&name);
            };
        }
    }

    /// The plain file at a path, open to read, none when there is none.
    pub(crate) fn file(&self, path: &[u8]) -> io::Result<Option<File>> {
        let (parent, leaf) = split(path)?;
        let Some(parent) = self.folder(parent)? else {
            return Ok(None);
        };
        match rustix::fs::openat(&parent, leaf, FILE, Mode::empty()) {
            Ok(file) => {
                let file = File::from(file);
                Ok(file.metadata()?.is_file().then_some(file))
            }
            Err(Errno::NOENT | Errno::LOOP) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// What the link at a path leads to, as it is written, none when there is no link.
    pub(crate) fn link(&self, path: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let (parent, leaf) = split(path)?;
        let Some(parent) = self.folder(parent)? else {
            return Ok(None);
        };
        match rustix::fs::readlinkat(&parent, leaf, Vec::new()) {
            Ok(target) => Ok(Some(target.into_bytes())),
            Err(Errno::NOENT | Errno::INVAL) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Makes a new empty file at a path of the host's own.
    pub(crate) fn create(&self, path: &[u8]) -> io::Result<File> {
        self.create_as(path, Mode::from_raw_mode(0o644))
    }

    /// Makes a new empty file at a path, with a mode. Output: it, open to be written, or the
    /// error, `AlreadyExists` for a taken path.
    pub(crate) fn create_as(&self, path: &[u8], mode: Mode) -> io::Result<File> {
        const NEW: OFlags = OFlags::WRONLY
            .union(OFlags::CREATE)
            .union(OFlags::EXCL)
            .union(OFlags::NOFOLLOW)
            .union(OFlags::CLOEXEC);
        let (parent, leaf) = split(path)?;
        let parent = self.folder(parent)?.ok_or(ErrorKind::NotFound)?;
        let made = rustix::fs::openat(&parent, leaf, NEW, mode)?;
        Ok(File::from(made))
    }

    /// Makes each folder of a path that is absent. Inputs: the path and the mode each gets,
    /// none for the usual one. Output: the error when something else stands in the way.
    pub(crate) fn make(&self, path: &[u8], mode: impl Fn(&[u8]) -> Option<u32>) -> io::Result<()> {
        split(path)?;
        for folder in folders_of(path).chain([path]) {
            let (parent, leaf) = split(folder)?;
            let parent = self.folder(parent)?.ok_or(ErrorKind::NotADirectory)?;
            match rustix::fs::mkdirat(&parent, leaf, Mode::from_raw_mode(0o777)) {
                Ok(()) => {}
                Err(Errno::EXIST) => continue,
                Err(error) => return Err(error.into()),
            }
            if let Some(mode) = mode(folder) {
                let made = rustix::fs::openat(&parent, leaf, FOLDER, Mode::empty())?;
                #[allow(clippy::useless_conversion)]
                let raw = mode.try_into().map_err(|_| ErrorKind::InvalidInput)?;
                rustix::fs::fchmod(&made, Mode::from_raw_mode(raw))?;
            }
        }
        Ok(())
    }

    /// Gives the folder at a path a mode, whatever rights to it there are.
    #[allow(clippy::useless_conversion)]
    pub(crate) fn set_mode(&self, path: &[u8], mode: u32) -> io::Result<()> {
        let (parent, leaf) = split(path)?;
        let parent = self.folder(parent)?.ok_or(ErrorKind::NotFound)?;
        let mode = mode.try_into().map_err(|_| ErrorKind::InvalidInput)?;
        let mode = Mode::from_raw_mode(mode);
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let held = rustix::fs::openat(&parent, leaf, FOLDER | OFlags::PATH, Mode::empty())?;
            let at = format!("/proc/self/fd/{}", held.as_raw_fd());
            Ok(rustix::fs::chmod(at, mode)?)
        }
        #[cfg(not(target_os = "linux"))]
        Ok(rustix::fs::chmodat(
            &parent,
            leaf,
            mode,
            AtFlags::SYMLINK_NOFOLLOW,
        )?)
    }

    /// Gives the owner every right to the folder at a path and to those in it, as far as the
    /// disk lets it.
    pub(crate) fn open_up(&self, path: &[u8]) {
        let mut folders = vec![path.to_vec()];
        while let Some(folder) = folders.pop() {
            let Ok(Stood::Folder(mode)) = self.stood(&folder) else {
                continue;
            };
            if mode & 0o700 != 0o700 {
                let _ = self.set_mode(&folder, mode | 0o700);
            }
            let names = self.names(&folder).unwrap_or_default();
            folders.extend(
                names
                    .iter()
                    .map(|(name, _)| [&folder[..], b"/", name].concat()),
            );
        }
    }

    /// Renames what stands at a path to a path below another folder, whose folders are
    /// there, replacing nothing. A disk that cannot do that in one step first gets an empty
    /// file at the new path, which no other program can then make, and the file goes over it.
    /// Output: the error, `AlreadyExists` for a taken path.
    pub(crate) fn rename(&self, from: &[u8], other: &Self, to: &[u8]) -> io::Result<()> {
        match self.rename_new(from, other, to) {
            Err(error) if error.kind() == ErrorKind::Unsupported => {}
            renamed => return renamed,
        }
        let ((folder, old), (into, new)) = (split(from)?, split(to)?);
        let folder = self.folder(folder)?.ok_or(ErrorKind::NotFound)?;
        rustix::fs::statat(&folder, old, AtFlags::SYMLINK_NOFOLLOW)?;
        drop(other.create(to)?);
        let into = other.folder(into)?.ok_or(ErrorKind::NotADirectory)?;
        rustix::fs::renameat(&folder, old, &into, new).map_err(|error| {
            let _ = rustix::fs::unlinkat(&into, new, AtFlags::empty());
            error.into()
        })
    }

    /// Renames as [`Self::rename`] does, in one step of the disk or as a second name that then
    /// becomes the only one, so the file is the same one all along. Output: the error,
    /// `Unsupported` for a disk that can do neither, with nothing moved.
    fn rename_new(&self, from: &[u8], other: &Self, to: &[u8]) -> io::Result<()> {
        let ((from, old), (to, new)) = (split(from)?, split(to)?);
        did("move");
        let from = self.folder(from)?.ok_or(ErrorKind::NotFound)?;
        let to = other.folder(to)?.ok_or(ErrorKind::NotADirectory)?;
        let renamed = if lacks(Step::RenameNew) {
            Err(Errno::NOTSUP)
        } else {
            rustix::fs::renameat_with(&from, old, &to, new, RenameFlags::NOREPLACE)
        };
        match renamed {
            Err(Errno::INVAL | Errno::NOTSUP | Errno::NOSYS) => {}
            renamed => return Ok(renamed?),
        }
        let linked = if lacks(Step::Link) {
            Err(Errno::NOTSUP)
        } else {
            rustix::fs::linkat(&from, old, &to, new, AtFlags::empty())
        };
        match linked {
            Err(Errno::PERM | Errno::INVAL | Errno::NOTSUP | Errno::NOSYS) => {
                return Err(ErrorKind::Unsupported.into());
            }
            linked => linked?,
        }
        rustix::fs::unlinkat(&from, old, AtFlags::empty()).map_err(|error| {
            let _ = rustix::fs::unlinkat(&to, new, AtFlags::empty());
            error.into()
        })
    }

    /// Renames a file over whatever file is at another path, in one step.
    pub(crate) fn replace(&self, from: &[u8], to: &[u8]) -> io::Result<()> {
        let ((folder, old), (into, new)) = (split(from)?, split(to)?);
        let folder = self.folder(folder)?.ok_or(ErrorKind::NotFound)?;
        let into = self.folder(into)?.ok_or(ErrorKind::NotFound)?;
        Ok(rustix::fs::renameat(&folder, old, &into, new)?)
    }

    /// Removes the folder at a path when it is empty.
    pub(crate) fn remove_empty(&self, path: &[u8]) -> io::Result<()> {
        self.unlinked(path, AtFlags::REMOVEDIR)
    }

    /// Removes the file or link at a path of the host's own.
    pub(crate) fn remove_own(&self, path: &[u8]) -> io::Result<()> {
        self.unlinked(path, AtFlags::empty())
    }

    /// Removes a folder of the host's own with everything in it.
    pub(crate) fn remove_all_own(&self, path: &[u8]) -> io::Result<()> {
        for (name, _) in self.names(path)? {
            let path = [path, b"/", &name].concat();
            match self.stood(&path)? {
                Stood::Folder(_) => self.remove_all_own(&path)?,
                Stood::Thing(_) => self.remove_own(&path)?,
                Stood::Nothing => {}
            }
        }
        match self.remove_empty(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            removed => removed,
        }
    }

    /// Removes the folder at a path and those in it that hold no file, and no file.
    pub(crate) fn remove_empty_all(&self, path: &[u8]) {
        for (name, _) in self.names(path).unwrap_or_default() {
            let path = [path, b"/", &name].concat();
            if let Ok(Stood::Folder(_)) = self.stood(&path) {
                self.remove_empty_all(&path);
            }
        }
        let _ = self.remove_empty(path);
    }

    fn unlinked(&self, path: &[u8], flags: AtFlags) -> io::Result<()> {
        did("remove");
        let (parent, leaf) = split(path)?;
        let parent = self.folder(parent)?.ok_or(ErrorKind::NotFound)?;
        Ok(rustix::fs::unlinkat(parent.as_fd(), leaf, flags)?)
    }
}

/// The names folders hold, each folder read once.
#[derive(Default)]
pub(crate) struct Names(BTreeMap<Vec<u8>, Vec<(Vec<u8>, u64)>>);

impl Names {
    /// The name the disk has for what stands at a path, which can differ from the path's in
    /// letter case or accent form. Inputs: the folder and the path. Output: the name.
    pub(crate) fn real(&mut self, below: &Below, path: &[u8]) -> io::Result<Vec<u8>> {
        let (parent, leaf) = split(path)?;
        if !self.0.contains_key(parent) {
            self.0.insert(parent.to_vec(), below.names(parent)?);
        }
        let held = &self.0[parent];
        if held.iter().any(|(name, _)| name == leaf) {
            return Ok(leaf.to_vec());
        }
        let folder = below.folder(parent)?.ok_or(ErrorKind::NotFound)?;
        let found = rustix::fs::statat(&folder, leaf, AtFlags::SYMLINK_NOFOLLOW)?;
        #[allow(clippy::unnecessary_cast)]
        let number = found.st_ino as u64;
        let same = held.iter().find(|(_, held)| *held == number);
        Ok(same.map_or_else(|| leaf.to_vec(), |(name, _)| name.clone()))
    }
}
