use std::fs::File;
use std::io::{self, ErrorKind};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use rustix::fs::{Access, AtFlags, Dir, FileType, Mode, OFlags, RenameFlags, Stat};
use rustix::io::Errno;

use super::{About, Kind, Listing, Mark, Step, Stood, Told, did, folders_of, lacks, one, split};

const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const FILE: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

/// The mode of a file only its owner has rights to, theirs to run included, which no git gives
/// one.
const PRIVATE: u32 = 0o700;

impl Mark {
    #[allow(clippy::unnecessary_cast)]
    fn of(found: &Stat) -> Self {
        Self {
            number: found.st_ino as u64,
            size: found.st_size as u64,
            written: (found.st_mtime as i64, found.st_mtime_nsec as i64),
        }
    }
}

/// What tells an open file from another program's of its name. Input: the file.
///
/// # Errors
///
/// The disk's own.
pub fn told(file: &File) -> io::Result<Told> {
    let found = file.metadata()?;
    Ok(Told {
        number: found.ino(),
        names: found.nlink(),
        private: found.mode() & 0o777 == PRIVATE,
    })
}

/// An open folder and everything below it. Every path is relative to it, every part of a
/// path is opened from the one before, and no link is followed at any level, so nothing
/// outside the folder is read, written or moved.
pub struct Below(OwnedFd);

impl AsFd for Below {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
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
        entries.push((name.to_vec(), kind.into()));
    }
    Ok((entries, true))
}

impl From<FileType> for Kind {
    fn from(kind: FileType) -> Self {
        match kind {
            FileType::Directory => Self::Folder,
            FileType::RegularFile => Self::File,
            _ => Self::Other,
        }
    }
}

impl About {
    #[allow(clippy::unnecessary_cast, clippy::useless_conversion)]
    fn of(found: &Stat) -> Self {
        Self {
            kind: FileType::from_raw_mode(found.st_mode).into(),
            disk: found.st_dev as u64,
            number: found.st_ino as u64,
            size: found.st_size as u64,
            written: (found.st_mtime as i64, found.st_mtime_nsec as i64),
            changed: (found.st_ctime as i64, found.st_ctime_nsec as i64),
            rights: u32::from(found.st_mode),
            names: found.st_nlink as u64,
            own: Some(found.st_uid == rustix::process::geteuid().as_raw()),
        }
    }
}

/// What the disk says of an open file. Input: the file.
///
/// # Errors
///
/// The disk's own.
pub fn about(file: &File) -> io::Result<About> {
    Ok(About::of(&rustix::fs::fstat(file)?))
}

/// What stands at a path of the disk, a link at its end as itself. Input: the path, whose folders
/// may be reached through links. Output: what the disk says of it, or none when nothing is there.
///
/// # Errors
///
/// The disk's own.
pub fn look(path: &Path) -> io::Result<Option<About>> {
    looked(rustix::fs::lstat(path))
}

fn judged(file: File) -> io::Result<File> {
    match file.metadata()?.is_file() {
        true => Ok(file),
        false => Err(ErrorKind::InvalidData.into()),
    }
}

/// Opens the plain file at a path of the disk to read it, never through a link at its end and never
/// waiting for the other end of a pipe. Input: the path, whose folders may be reached through links.
///
/// # Errors
///
/// [`ErrorKind::InvalidData`] or the disk's own for a link or anything else that is no plain file.
pub fn plain(path: &Path) -> io::Result<File> {
    judged(rustix::fs::open(path, FILE, Mode::empty())?.into())
}

/// Opens the plain file a path of the disk leads to, through links too, to read it. It never waits
/// for the other end of a pipe. Input: the path.
///
/// # Errors
///
/// [`ErrorKind::InvalidData`] for anything but a plain file, or the disk's own.
pub fn linked(path: &Path) -> io::Result<File> {
    const LEAD: OFlags = OFlags::RDONLY
        .union(OFlags::NONBLOCK)
        .union(OFlags::CLOEXEC);
    judged(rustix::fs::open(path, LEAD, Mode::empty())?.into())
}

fn looked(found: rustix::io::Result<Stat>) -> io::Result<Option<About>> {
    match found {
        Ok(found) => Ok(Some(About::of(&found))),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Writes out an open file the host wrote. The disk may still hold it in its own cache, which
/// [`Below::flush_through`] empties. Input: the file, open to write.
///
/// # Errors
///
/// The disk's own.
pub fn flush(file: &File) -> io::Result<()> {
    Ok(rustix::fs::fsync(file)?)
}

/// The folder a step is done in: the held one, or one opened below it.
enum At<'a> {
    Held(BorrowedFd<'a>),
    Below(OwnedFd),
}

impl AsFd for At<'_> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        match self {
            Self::Held(folder) => *folder,
            Self::Below(folder) => folder.as_fd(),
        }
    }
}

impl Below {
    /// Opens a folder that is no link itself. Input: its path. Output: it, or the error.
    ///
    /// # Errors
    ///
    /// The disk's own, a folder that is a link included.
    pub fn open(folder: &Path) -> io::Result<Self> {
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
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    pub fn below(&self, path: &[u8]) -> io::Result<Option<Self>> {
        if !path.is_empty() {
            split(path)?;
        }
        Ok(self.folder(path)?.map(Self))
    }

    /// The folder a step at a path is done in, this one itself for an empty path, none when there is
    /// none.
    fn at(&self, path: &[u8]) -> io::Result<Option<At<'_>>> {
        match path.is_empty() {
            true => Ok(Some(At::Held(self.0.as_fd()))),
            false => Ok(self.folder(path)?.map(At::Below)),
        }
    }

    /// This folder opened once more for an empty path, or the one at a path, none when there is
    /// none.
    pub(super) fn down(&self, path: &[u8]) -> io::Result<Option<Self>> {
        Ok(self.folder(path)?.map(Self))
    }

    /// The first `most` entries of this folder, fewer once the time is over. Output: them, and
    /// whether they are all of them.
    pub(super) fn listing(
        &self,
        most: usize,
        over: &dyn Fn() -> bool,
    ) -> io::Result<(Listing, bool)> {
        listed(&self.0, most, over)
    }

    /// The folder by a name in this one, none only when nothing has the name.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for anything but one name, and the disk's own for a link or
    /// anything else that is no folder.
    pub fn inside(&self, name: &[u8]) -> io::Result<Option<Self>> {
        let name = one(name)?;
        did("open");
        match rustix::fs::openat(&self.0, name, FOLDER, Mode::empty()) {
            Ok(found) => Ok(Some(Self(found))),
            Err(Errno::NOENT) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// The plain file by a name in this folder, open to read, none only when nothing has the name.
    /// The open waits for no other end of a pipe.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for anything but one name, [`ErrorKind::InvalidData`] or the
    /// disk's own for a link or anything else that is no plain file.
    pub fn plain(&self, name: &[u8]) -> io::Result<Option<File>> {
        let name = one(name)?;
        did("open");
        let file = match rustix::fs::openat(&self.0, name, FILE, Mode::empty()) {
            Ok(found) => File::from(found),
            Err(Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        judged(file).map(Some)
    }

    /// [`Self::plain`], which waits for no other program on this system either.
    ///
    /// # Errors
    ///
    /// As [`Self::plain`].
    pub fn plain_now(&self, name: &[u8]) -> io::Result<Option<File>> {
        self.plain(name)
    }

    /// Makes a new folder by a name in this one, which others may look into where this one lets
    /// them. Output: it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::AlreadyExists`] when anything has the name, [`ErrorKind::InvalidInput`] for
    /// anything but one name, or the disk's own.
    pub fn make_new(&self, name: &[u8]) -> io::Result<Self> {
        rustix::fs::mkdirat(&self.0, one(name)?, Mode::from_raw_mode(0o755))?;
        self.inside(name)?.ok_or(ErrorKind::NotFound.into())
    }

    /// What the disk says of this folder.
    ///
    /// # Errors
    ///
    /// The disk's own.
    pub fn about(&self) -> io::Result<About> {
        Ok(About::of(&rustix::fs::fstat(&self.0)?))
    }

    /// What the disk says of what stands at a path, a link as itself, none when nothing does.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    pub fn look(&self, path: &[u8]) -> io::Result<Option<About>> {
        let (parent, leaf) = split(path)?;
        let Some(parent) = self.at(parent)? else {
            return Ok(None);
        };
        looked(rustix::fs::statat(&parent, leaf, AtFlags::SYMLINK_NOFOLLOW))
    }

    /// Whether a file could be reached by its name through the folder at a path, this folder for
    /// an empty one, also when its names cannot be read. Where that cannot be told, it says yes.
    pub fn is_enterable(&self, path: &[u8]) -> bool {
        let path = if path.is_empty() { b"." } else { path };
        let may = rustix::fs::accessat(&self.0, path, Access::EXEC_OK, AtFlags::EACCESS);
        !matches!(may, Err(Errno::ACCESS | Errno::PERM | Errno::NOENT))
    }

    /// Writes out which names this folder has. The disk may still hold that in its own cache.
    ///
    /// # Errors
    ///
    /// The disk's own.
    pub fn flush(&self) -> io::Result<()> {
        Ok(rustix::fs::fsync(&self.0)?)
    }

    /// Writes out which names this folder has, and has the disk keep everything written out before,
    /// past its own cache.
    ///
    /// # Errors
    ///
    /// The disk's own.
    pub fn flush_through(&self) -> io::Result<()> {
        File::from(self.0.try_clone()?).sync_all()
    }

    /// Whether [`Self::exchange`] can be done on this system at all. A disk may refuse it all the same.
    pub fn exchanges(&self) -> bool {
        true
    }

    /// Exchanges what stands by a name in this folder with what stands by a name in another one,
    /// in one step, so that a stop leaves each name with one of the two whole.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for anything but one name each, or the disk's own, with nothing
    /// moved.
    pub fn exchange(&self, name: &[u8], other: &Self, theirs: &[u8]) -> io::Result<()> {
        let (name, theirs) = (one(name)?, one(theirs)?);
        let flags = RenameFlags::EXCHANGE;
        Ok(rustix::fs::renameat_with(
            &self.0, name, &other.0, theirs, flags,
        )?)
    }

    /// Whether this folder and another held one are one folder of the disk, whatever names they
    /// were reached by. Input: the other.
    ///
    /// # Errors
    ///
    /// The disk's own.
    pub fn same_folder(&self, other: &Self) -> io::Result<bool> {
        let (one, two) = (rustix::fs::fstat(&self.0)?, rustix::fs::fstat(&other.0)?);
        Ok((one.st_dev, one.st_ino) == (two.st_dev, two.st_ino))
    }

    /// What stands at a path, a link as itself.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    #[allow(clippy::useless_conversion)]
    pub fn stood(&self, path: &[u8]) -> io::Result<Stood> {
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
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    #[allow(clippy::unnecessary_cast)]
    pub fn changed_ms(&self, path: &[u8]) -> io::Result<u64> {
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

    /// The names in the folder at a path with their file numbers, those in this folder itself
    /// for an empty path, none for no folder.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    pub fn names(&self, path: &[u8]) -> io::Result<Vec<(Vec<u8>, u64)>> {
        self.names_up_to(path, usize::MAX)
    }

    /// The first names in the folder at a path as [`Self::names`] gives them. Inputs: the path
    /// and how many names are read at most.
    ///
    /// # Errors
    ///
    /// As [`Self::names`].
    pub fn names_up_to(&self, path: &[u8], most: usize) -> io::Result<Vec<(Vec<u8>, u64)>> {
        if !path.is_empty() {
            split(path)?;
        }
        let Some(folder) = self.folder(path)? else {
            return Ok(Vec::new());
        };
        let mut names = Vec::new();
        for entry in Dir::read_from(&folder)? {
            let entry = entry?;
            let name = entry.file_name().to_bytes();
            if matches!(name, b"." | b"..") {
                continue;
            }
            did("entry");
            if names.len() == most {
                break;
            }
            names.push((name.to_vec(), entry.ino()));
        }
        Ok(names)
    }

    /// The plain file at a path, open to read, none when there is none.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    pub fn file(&self, path: &[u8]) -> io::Result<Option<File>> {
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
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    pub fn link(&self, path: &[u8]) -> io::Result<Option<Vec<u8>>> {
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
    ///
    /// # Errors
    ///
    /// As [`Self::create_private`].
    pub fn create(&self, path: &[u8]) -> io::Result<File> {
        self.create_as(path, Mode::from_raw_mode(0o644))
    }

    /// Gives the bytes of an open file a second file of their own, by a new name in this folder,
    /// that takes no room until one of the two is written to. Inputs: the file and the name.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] with nothing made on a disk or system that shares no bytes
    /// between files, [`ErrorKind::AlreadyExists`] for a taken name, or the disk's own.
    #[cfg(target_os = "macos")]
    pub fn share(&self, from: &File, name: &[u8]) -> io::Result<()> {
        use rustix::fs::CloneFlags;
        let name = one(name)?;
        Ok(rustix::fs::fclonefileat(
            from,
            &self.0,
            name,
            CloneFlags::NOFOLLOW,
        )?)
    }

    /// Would give the bytes of an open file a second file by a new name in this folder, which this
    /// system is not asked for. Inputs: the file and the name.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`], always, with nothing made.
    #[cfg(not(target_os = "macos"))]
    pub fn share(&self, _from: &File, _name: &[u8]) -> io::Result<()> {
        Err(ErrorKind::Unsupported.into())
    }

    /// Makes a new empty file at a path that only its owner has rights to.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::AlreadyExists`] for a taken path, or the disk's own.
    pub fn create_private(&self, path: &[u8]) -> io::Result<File> {
        self.create_as(path, Mode::RWXU)
    }

    fn create_as(&self, path: &[u8], mode: Mode) -> io::Result<File> {
        const NEW: OFlags = OFlags::WRONLY
            .union(OFlags::CREATE)
            .union(OFlags::EXCL)
            .union(OFlags::NOFOLLOW)
            .union(OFlags::CLOEXEC);
        let (parent, leaf) = split(path)?;
        let parent = self.at(parent)?.ok_or(ErrorKind::NotFound)?;
        let made = rustix::fs::openat(&parent, leaf, NEW, mode)?;
        Ok(File::from(made))
    }

    /// The number the disk tells what stands at a path by, a link as itself.
    #[allow(clippy::unnecessary_cast)]
    pub(super) fn number(&self, path: &[u8]) -> io::Result<u64> {
        let (parent, leaf) = split(path)?;
        let folder = self.folder(parent)?.ok_or(ErrorKind::NotFound)?;
        let found = rustix::fs::statat(&folder, leaf, AtFlags::SYMLINK_NOFOLLOW)?;
        Ok(found.st_ino as u64)
    }

    /// Makes each folder of a path that is absent. Inputs: the path and the mode each gets,
    /// none for the usual one. Output: the error when something else stands in the way.
    ///
    /// # Errors
    ///
    /// When something else stands in the way, or the disk's own.
    pub fn make(&self, path: &[u8], mode: impl Fn(&[u8]) -> Option<u32>) -> io::Result<()> {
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

    /// Makes a folder at a path inside the folder at it and removes it again, which leaves that
    /// folder as one whose content changed last, not as one that was moved or given other rights.
    /// Where something stands under that name already, nothing is done.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    pub fn touch(&self, path: &[u8]) -> io::Result<()> {
        const NAME: &str = ".crazyagent-opened";
        let folder = self.folder(path)?.ok_or(ErrorKind::NotFound)?;
        match rustix::fs::mkdirat(&folder, NAME, Mode::RWXU) {
            Ok(()) => Ok(rustix::fs::unlinkat(&folder, NAME, AtFlags::REMOVEDIR)?),
            Err(Errno::EXIST) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    /// Gives the folder at a path a mode, whatever rights to it there are.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    #[allow(clippy::useless_conversion)]
    pub fn set_mode(&self, path: &[u8], mode: u32) -> io::Result<()> {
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

    /// Renames what stands at a path to a path below another folder, whose folders are
    /// there, replacing nothing. A disk that cannot do that in one step first gets an empty
    /// file at the new path, which no other program can then make, and the file goes over it.
    /// Output: the error, `AlreadyExists` for a taken path.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::AlreadyExists`] for a taken path, or the disk's own.
    pub fn rename(&self, from: &[u8], other: &Self, to: &[u8]) -> io::Result<()> {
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
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    pub fn replace(&self, from: &[u8], to: &[u8]) -> io::Result<()> {
        let ((folder, old), (into, new)) = (split(from)?, split(to)?);
        let folder = self.folder(folder)?.ok_or(ErrorKind::NotFound)?;
        let into = self.folder(into)?.ok_or(ErrorKind::NotFound)?;
        Ok(rustix::fs::renameat(&folder, old, &into, new)?)
    }

    /// Gives a file that came from an agent's box the rights a new file in its folder gets, so
    /// that the box can no longer change it. Here a file has no rights a box gave it, and this
    /// does nothing. Inputs: the path and the mark the file has.
    ///
    /// # Errors
    ///
    /// None here.
    pub fn list_again(&self, _path: &[u8], _ours: Mark) -> io::Result<()> {
        Ok(())
    }

    /// Removes the folder at a path when it is empty.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    pub fn remove_empty(&self, path: &[u8]) -> io::Result<()> {
        self.unlinked(path, AtFlags::REMOVEDIR)
    }

    /// Removes the file or link at a path of the host's own.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    pub fn remove_own(&self, path: &[u8]) -> io::Result<()> {
        self.unlinked(path, AtFlags::empty())
    }

    /// Removes a folder of the host's own with everything in it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below,
    /// or the disk's own.
    pub fn remove_all_own(&self, path: &[u8]) -> io::Result<()> {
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

    /// Removes a folder of the host's own with everything in it, as [`Self::remove_all_own`],
    /// which has no bound on the tree here.
    ///
    /// # Errors
    ///
    /// As [`Self::remove_all_own`].
    pub fn remove_whole_own(&self, path: &[u8]) -> io::Result<()> {
        self.remove_all_own(path)
    }

    /// Removes the folder at a path and those in it that hold no file, and no file.
    pub fn remove_empty_all(&self, path: &[u8]) {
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
        Ok(rustix::fs::unlinkat(&parent, leaf, flags)?)
    }
}
