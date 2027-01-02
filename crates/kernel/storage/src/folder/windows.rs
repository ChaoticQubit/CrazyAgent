use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsHandle, BorrowedHandle};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crazyagent_win_sandbox::dacl::trusted_owner;
use crazyagent_win_sandbox::file_id;
use crazyagent_win_sandbox::name::{refused, same_in_any_case};
use crazyagent_win_sandbox::private::{self, Kind, Listed, Mode, PassedOn, Stat};

use super::{
    About, Kind as What, Listing, Mark, Step, Stood, Stopped, Told, folders_of, lacks, one, split,
};

const LIST_OR_READ: u32 = 0x0000_0001;
const ADD_FILE: u32 = 0x0000_0002;
const ADD_FOLDER: u32 = 0x0000_0004;
const TRAVERSE: u32 = 0x0000_0020;
const DELETE_CHILD: u32 = 0x0000_0040;
const READ_ATTRIBUTES: u32 = 0x0000_0080;
const DELETE: u32 = 0x0001_0000;
const READ_CONTROL: u32 = 0x0002_0000;

const FOLDER: u32 = LIST_OR_READ | TRAVERSE | READ_ATTRIBUTES | READ_CONTROL;
const EVERY_RIGHT: u32 = FOLDER | ADD_FILE | ADD_FOLDER | DELETE_CHILD | DELETE;

const SHARE_ALL: u32 = 0x7;
const OPEN_FOLDER_TOO: u32 = 0x0200_0000;
const OPEN_FOLDER_AS_ITSELF: u32 = OPEN_FOLDER_TOO | 0x0020_0000;

pub(super) const IS_FOLDER: u32 = 0x0000_0010;
const IS_LINK: u32 = 0x0000_0400;
const IN_THE_CLOUD: u32 = 0x0000_1000 | 0x0004_0000 | 0x0040_0000;

const NOT_ALLOWED: i32 = 5;
pub(super) const SHARED: i32 = 32;
pub(super) const LOCKED: i32 = 33;
const LEAVING: i32 = 303;

/// The mode every folder is told to have.
const FOLDER_MODE: u32 = 0o755;

/// The rights of others than the owner in a mode.
const OTHERS: u32 = 0o077;

/// The ticks of 100 nanoseconds from 1601, where Windows counts from, to 1970, and in a second.
const TICKS_TO_1970: i64 = 116_444_736_000_000_000;
const TICKS_IN_A_SECOND: i64 = 10_000_000;

/// The most parts of one path, and folders in each other that one removal goes down.
const PARTS_MAX: usize = 256;

/// The most entries one removal looks at.
const ENTRIES_MAX: usize = 1_048_576;

/// How many entries of a folder are listed before the time is asked.
pub(super) const LISTED_AT_ONCE: usize = 16_384;

/// How many entries of each folder a removal with no bound on the tree holds at once.
pub(super) const ENTRIES_AT_ONCE: usize = 128;

/// How long one step waits for another program to let go of a file, how long all steps below
/// one held folder do, after which each is tried once more only, and how long it is between two
/// tries. One try takes up to half a second when that program does not answer.
pub(super) const STEP_WAIT: Duration = Duration::from_secs(2);
const WAIT_IN_ALL: Duration = Duration::from_secs(10);
pub(super) const BETWEEN: Duration = Duration::from_millis(25);

/// One try that another program stopped: how long it took with the pause before it, and whether
/// the wait it is part of was over then.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(super) struct Try {
    pub(super) took: Duration,
    pub(super) last: bool,
}

#[cfg(test)]
thread_local! {
    /// The tries of this thread's steps, in order.
    pub(super) static TRIES: std::cell::RefCell<Vec<Try>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What tells an open file from another program's of its name. Input: the file, as [`Below`]
/// opens or makes one.
///
/// # Errors
///
/// The disk's own.
pub fn told(file: &File) -> io::Result<Told> {
    Ok(Told {
        number: number(&private::stat(file)?)?,
        names: u64::from(private::facts(file)?.links),
        private: private::has_private_list(file)?,
    })
}

/// What the disk says of an open file. Input: the file, as [`Below`] opens or makes one.
///
/// # Errors
///
/// The disk's own.
pub fn about(file: &File) -> io::Result<About> {
    let own = trusted_owner(&private::facts(file)?.owner, &private::user_sid()?);
    said(&private::stat(file)?, Some(own))
}

/// What stands at a path of the disk, a link or junction at its end as itself. Input: the path,
/// whose folders may be reached through links. Output: what the disk says of it, or none when
/// nothing is there.
///
/// # Errors
///
/// [`ErrorKind::InvalidInput`] as [`plain`] gives it, but not for the root of a drive,
/// [`ErrorKind::Unsupported`] on a disk that tells files by longer numbers than NTFS, or the disk's
/// own.
pub fn look(path: &Path) -> io::Result<Option<About>> {
    match itself(path, READ_ATTRIBUTES) {
        Ok(opened) => said(&private::stat(&opened)?, None).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Writes out an open file the host wrote, past the disk's own cache. Input: the file, open to
/// write.
///
/// # Errors
///
/// The disk's own.
pub fn flush(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// Opens the plain file at a path of the disk to read it, never through a link or junction at its
/// end. Input: the path, whose folders may be reached through links.
///
/// # Errors
///
/// [`ErrorKind::InvalidData`] for a link or anything else that is no plain file,
/// [`ErrorKind::InvalidInput`] for a path with no last name, with one Windows would respell or take
/// for a device or a stream, or with a drive but not its root, as in `a:name`,
/// [`ErrorKind::PermissionDenied`] for a file still in the cloud, or the disk's own.
pub fn plain(path: &Path) -> io::Result<File> {
    path.file_name().ok_or(ErrorKind::InvalidInput)?;
    let file = itself(path, LIST_OR_READ | READ_ATTRIBUTES | READ_CONTROL)?;
    let found = private::stat(&file)?;
    if !is_plain(&found) {
        return Err(ErrorKind::InvalidData.into());
    }
    on_this_computer(&found)?;
    Ok(file)
}

/// Opens the plain file a path of the disk leads to, through links too, to read it. Input: the
/// path.
///
/// # Errors
///
/// [`ErrorKind::InvalidData`] for anything but a plain file, [`ErrorKind::InvalidInput`] as
/// [`plain`] gives it, or the disk's own.
pub fn linked(path: &Path) -> io::Result<File> {
    path.file_name().ok_or(ErrorKind::InvalidInput)?;
    let access = LIST_OR_READ | READ_ATTRIBUTES | READ_CONTROL;
    let file = at(path, access, OPEN_FOLDER_TOO)?;
    match is_plain(&private::stat(&file)?) {
        true => Ok(file),
        false => Err(ErrorKind::InvalidData.into()),
    }
}

/// Refuses a file whose bytes an open would fetch.
fn on_this_computer(found: &Stat) -> io::Result<()> {
    if found.attributes & IN_THE_CLOUD == 0 {
        return Ok(());
    }
    let why = "a file is still in the cloud and not on this computer";
    Err(io::Error::new(ErrorKind::PermissionDenied, why))
}

/// Opens what stands at a path as itself, without waiting for another program's lock on it.
fn itself(path: &Path, access: u32) -> io::Result<File> {
    at(path, access, OPEN_FOLDER_AS_ITSELF)
}

/// Opens what a path leads to, without waiting for another program's lock on it. Every open by a
/// path goes through here. Inputs: the path, the access and the flags. Output: the handle,
/// [`ErrorKind::InvalidInput`] with nothing opened for a path [`names_one_entry`] refuses, or the
/// disk's own error.
fn at(path: &Path, access: u32, flags: u32) -> io::Result<File> {
    names_one_entry(path)?;
    private::bounded(|| {
        OpenOptions::new()
            .access_mode(access)
            .share_mode(SHARE_ALL)
            .custom_flags(flags)
            .open(path)
    })
}

/// Refuses a path whose last name Windows would respell or take for a device or a stream, and one
/// with a drive but not its root. Windows reads that one from wherever the process is on the drive,
/// and a folder joined with a name like `a:b` becomes one. The root of a drive has no last name and
/// passes. Input: the path.
fn names_one_entry(path: &Path) -> io::Result<()> {
    let on_a_drive = matches!(path.components().next(), Some(Component::Prefix(_)));
    if on_a_drive && !path.has_root() {
        let why = format!("the path {path:?} has a drive but does not start at its root");
        return Err(io::Error::new(ErrorKind::InvalidInput, why));
    }
    match path.file_name() {
        Some(name) => one_part(name.as_encoded_bytes()).map(drop),
        None => Ok(()),
    }
}

fn said(found: &Stat, own: Option<bool>) -> io::Result<About> {
    let kind = if is_link(found) {
        What::Other
    } else if is_folder(found) {
        What::Folder
    } else {
        What::File
    };
    Ok(About {
        kind,
        disk: found.volume,
        number: number(found)?,
        size: found.len,
        written: since_1970(found.written),
        changed: since_1970(found.changed),
        rights: found.attributes,
        names: u64::from(found.links),
        own,
    })
}

/// The number NTFS tells a file by, or the error for a disk that needs a longer one.
fn number(found: &Stat) -> io::Result<u64> {
    let (low, high) = found.id.split_at(8);
    let low = <[u8; 8]>::try_from(low).expect("eight of sixteen");
    if high.iter().any(|byte| *byte != 0) {
        return Err(unsupported());
    }
    Ok(u64::from_le_bytes(low))
}

fn unsupported() -> io::Error {
    let why = "a project's files are changed only on a local NTFS disk";
    io::Error::new(ErrorKind::Unsupported, why)
}

/// The seconds and nanoseconds since 1970 of a time of the disk.
fn since_1970(ticks: i64) -> (i64, i64) {
    let ticks = ticks.saturating_sub(TICKS_TO_1970);
    let within = ticks.rem_euclid(TICKS_IN_A_SECOND) * 100;
    (ticks.div_euclid(TICKS_IN_A_SECOND), within)
}

fn mark(found: &Stat) -> io::Result<Mark> {
    Ok(Mark {
        number: number(found)?,
        size: found.len,
        written: since_1970(found.written),
    })
}

/// Whether an entry is a link, which here is every reparse point: a junction, a link, a mount
/// point, an app's alias or a file still in the cloud.
fn is_link(found: &Stat) -> bool {
    found.attributes & IS_LINK != 0 || found.reparse_tag != 0
}

fn is_folder(found: &Stat) -> bool {
    found.attributes & IS_FOLDER != 0 && !is_link(found)
}

/// Whether an open handle names a real folder, on any disk.
fn is_real_folder(opened: &File) -> io::Result<bool> {
    let attributes = opened.metadata()?.file_attributes();
    Ok(attributes & (IS_FOLDER | IS_LINK) == IS_FOLDER)
}

fn absent(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// The parts of a path, or the error for one that holds a name Windows would respell, take for
/// a device or a stream, or not hold.
pub(super) fn parts(path: &[u8]) -> io::Result<Vec<&OsStr>> {
    let mut parts = Vec::new();
    for part in path
        .split(|byte| *byte == b'/')
        .filter(|part| !part.is_empty())
    {
        let name = str::from_utf8(part).ok().filter(|name| !refused(name));
        let name = name.ok_or_else(|| {
            let part = String::from_utf8_lossy(part);
            let why = format!("Windows has no file of the name {part:?}");
            io::Error::new(ErrorKind::InvalidInput, why)
        })?;
        parts.push(OsStr::new(name));
    }
    if parts.len() > PARTS_MAX {
        let why = "a path goes down through too many folders";
        return Err(io::Error::new(ErrorKind::InvalidInput, why));
    }
    Ok(parts)
}

/// The parts of a path to an entry below, its last one apart.
fn entry_parts(path: &[u8]) -> io::Result<(Vec<&OsStr>, &OsStr)> {
    split(path)?;
    let mut parts = parts(path)?;
    let leaf = parts.pop().ok_or(ErrorKind::InvalidInput)?;
    Ok((parts, leaf))
}

/// The one name a step right in a held folder takes, or the error for anything else.
fn one_part(name: &[u8]) -> io::Result<&OsStr> {
    Ok(entry_parts(one(name)?)?.1)
}

fn is_plain(found: &Stat) -> bool {
    !is_link(found) && !is_folder(found)
}

/// The first entries of an open folder. A folder of more than [`LISTED_AT_ONCE`] is listed once more
/// from its start, four times as far each time, and the time is asked before each. Inputs: the folder,
/// how many entries are given at most and whether the time is over. Output: them, and whether they are
/// all of them, or [`ErrorKind::InvalidData`] where more than [`ENTRIES_MAX`] are there and asked for.
fn first_of(
    folder: &File,
    most: usize,
    over: &dyn Fn() -> bool,
) -> io::Result<(Vec<Listed>, bool)> {
    let enough = most.min(ENTRIES_MAX) + 1;
    let mut at_once = LISTED_AT_ONCE.min(enough);
    loop {
        let mut listed = private::listed_first(folder, at_once)?;
        if listed.len() < at_once {
            return Ok((listed, true));
        }
        if at_once == enough && most > ENTRIES_MAX {
            let why = "a folder holds more entries than one listing takes";
            return Err(io::Error::new(ErrorKind::InvalidData, why));
        }
        if at_once == enough || over() {
            listed.truncate(most);
            return Ok((listed, false));
        }
        at_once = at_once.saturating_mul(4).min(enough);
    }
}

/// What a removal takes away below a folder, which goes itself when nothing is left in it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goes {
    /// Folders that hold no file.
    Empty,
    /// Everything, within [`PARTS_MAX`] and [`ENTRIES_MAX`].
    Bounded,
    /// Everything, however deep the folders are in each other and however many entries there are.
    Whole,
}

impl Goes {
    fn listed(self, folder: &File) -> io::Result<Vec<Listed>> {
        match self {
            Self::Whole => private::listed_first(folder, ENTRIES_AT_ONCE),
            Self::Empty | Self::Bounded => private::listed(folder),
        }
    }
}

/// One folder of a removal: its handle, what is still to look at in it, and its name.
struct Level {
    folder: File,
    left: Vec<Listed>,
    name: OsString,
}

/// An open folder and everything below it. Every path is relative to it, every part of a
/// path is opened from the one before, and no reparse point is followed at any level, so
/// nothing outside the folder is read, written or moved. A path with a name Windows would respell
/// is refused before anything is done, and so is every change on a disk that is not a local
/// NTFS one. A step on a file another program has open waits a little and then stops with
/// [`Stopped`], with nothing changed, also when that program has a lock on the file it never gives
/// back.
pub struct Below {
    folder: File,
    /// Whether the disk is one files can be changed on.
    suits: bool,
    /// The milliseconds waited so far for other programs.
    waited: AtomicU64,
}

impl AsHandle for Below {
    fn as_handle(&self) -> BorrowedHandle<'_> {
        self.folder.as_handle()
    }
}

impl Below {
    pub(crate) const READ: u32 = LIST_OR_READ;
    pub(crate) const WRITE: u32 = ADD_FILE;
    pub(crate) const WRITE_AT_THE_END: u32 = ADD_FOLDER;

    /// Opens a folder that is no link itself. Input: its path. Output: it, or the error.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotADirectory`] for a link or anything else that is no folder,
    /// [`ErrorKind::InvalidInput`] as [`look`] gives it, or the disk's own.
    pub fn open(folder: &Path) -> io::Result<Self> {
        let opened = itself(folder, FOLDER)?;
        if !is_real_folder(&opened)? {
            return Err(ErrorKind::NotADirectory.into());
        }
        Self::held(opened)
    }

    fn held(folder: File) -> io::Result<Self> {
        Ok(Self {
            suits: private::local_ntfs(&folder)?,
            folder,
            waited: AtomicU64::new(0),
        })
    }

    /// Whether the disk keeps one number for a file from its making on and the rights it was made
    /// with, so that a file made here can be known again: a local NTFS disk does, and FAT32,
    /// exFAT, ReFS and a network drive are taken not to. Where it says no, every step that
    /// changes anything fails with [`ErrorKind::Unsupported`].
    pub fn tells_apart(&self) -> bool {
        self.suits
    }

    /// Whether this folder and another held one are one folder of the disk, whatever names they
    /// were reached by. Input: the other.
    ///
    /// # Errors
    ///
    /// The disk's own.
    pub fn same_folder(&self, other: &Self) -> io::Result<bool> {
        Ok(file_id(&self.folder)? == file_id(&other.folder)?)
    }

    /// Refuses a disk files cannot be changed on.
    pub(crate) fn may_change(&self) -> io::Result<()> {
        if self.suits {
            Ok(())
        } else {
            Err(unsupported())
        }
    }

    /// Refuses an open entry the disk lists under other names than the ones it was reached by, but
    /// for letter case: the short name it may have beside its own. A disk nothing is changed on is
    /// not asked. Inputs: the entry and the parts that led to it.
    fn by_its_name(&self, opened: &File, parts: &[&OsStr]) -> io::Result<()> {
        if !self.suits {
            return Ok(());
        }
        let place = crazyagent_win_sandbox::final_name(opened)?;
        let mut held = place.rsplit(|unit| *unit == u16::from(b'\\'));
        let same = parts.iter().rev().all(|part| {
            let asked: Vec<u16> = part.encode_wide().collect();
            held.next()
                .is_some_and(|held| same_in_any_case(held, &asked))
        });
        if same {
            return Ok(());
        }
        let why = "the disk lists this file under another name";
        Err(io::Error::new(ErrorKind::InvalidInput, why))
    }

    /// Opens each part from the one before. Output: the last one, or none when a part is absent
    /// or is no folder, a link included. Its name is not checked yet.
    fn reached(&self, parts: &[&OsStr]) -> io::Result<Option<File>> {
        let mut at = private::again(&self.folder, FOLDER)?;
        for part in parts {
            at = match private::open_at(&at, part, FOLDER, Kind::Folder) {
                Ok(next) => next,
                Err(error) if absent(&error) => return Ok(None),
                Err(error) => return Err(error),
            };
            if !is_real_folder(&at)? {
                return Ok(None);
            }
        }
        Ok(Some(at))
    }

    fn folder(&self, parts: &[&OsStr]) -> io::Result<Option<File>> {
        let folder = self.reached(parts)?;
        if let Some(folder) = &folder {
            self.by_its_name(folder, parts)?;
        }
        Ok(folder)
    }

    /// Opens what stands at a path as itself. Output: it with what the disk says of it, or none
    /// when nothing does.
    fn entry(&self, path: &[u8], access: u32) -> io::Result<Option<(File, Stat)>> {
        let (mut parts, leaf) = entry_parts(path)?;
        let below;
        let parent = if parts.is_empty() {
            &self.folder
        } else {
            match self.reached(&parts)? {
                Some(parent) => below = parent,
                None => return Ok(None),
            }
            &below
        };
        let opened = match private::open_at(parent, leaf, access | READ_ATTRIBUTES, Kind::Any) {
            Ok(opened) => opened,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        parts.push(leaf);
        self.by_its_name(&opened, &parts)?;
        let found = private::stat(&opened)?;
        Ok(Some((opened, found)))
    }

    /// Takes a step again while it fails with one of `codes`, which Windows gives for a file
    /// another program has open, as long as the bounds on waiting allow. A right the owner does not
    /// have gives [`NOT_ALLOWED`] too, so only a rename and a delete name it. Output: what the
    /// step gave, or [`Stopped`] with the path.
    fn patient<T>(
        &self,
        path: &[u8],
        codes: &[i32],
        mut step: impl FnMut() -> io::Result<T>,
    ) -> io::Result<T> {
        let began = Instant::now();
        let mut tried = began;
        loop {
            let error = match step() {
                Err(error) if error.raw_os_error().is_some_and(|it| codes.contains(&it)) => error,
                done => return done,
            };
            let now = Instant::now();
            let took = now - tried;
            let passed = u64::try_from(took.as_millis()).expect("a short time");
            self.waited.fetch_add(passed, Ordering::Relaxed);
            tried = now;
            let last = began.elapsed() >= STEP_WAIT || self.waited_enough();
            #[cfg(test)]
            TRIES.with_borrow_mut(|tries| tries.push(Try { took, last }));
            if last {
                let open = error.raw_os_error() == Some(SHARED);
                let kind = if open {
                    ErrorKind::ResourceBusy
                } else {
                    ErrorKind::PermissionDenied
                };
                let path = path.to_vec();
                return Err(io::Error::new(kind, Stopped { path, open }));
            }
            std::thread::sleep(BETWEEN);
        }
    }

    /// Whether the steps below this folder have waited as long as all of them may.
    fn waited_enough(&self) -> bool {
        Duration::from_millis(self.waited.load(Ordering::Relaxed)) >= WAIT_IN_ALL
    }

    /// The folder at a path, this one for an empty path, as one everything is reached below, none
    /// when there is none.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a path that could name anything but an entry below or
    /// holds a name Windows would respell, or the disk's own.
    pub fn below(&self, path: &[u8]) -> io::Result<Option<Self>> {
        if !path.is_empty() {
            split(path)?;
        }
        self.folder(&parts(path)?)?.map(Self::held).transpose()
    }

    /// This folder opened once more for an empty path, or the one at a path, none when there is
    /// none.
    pub(super) fn down(&self, path: &[u8]) -> io::Result<Option<Self>> {
        self.below(path)
    }

    /// The first `most` entries of this folder, fewer once the time is over. Output: them, and
    /// whether they are all of them.
    pub(super) fn listing(
        &self,
        most: usize,
        over: &dyn Fn() -> bool,
    ) -> io::Result<(Listing, bool)> {
        let (listed, whole) = first_of(&self.folder, most, over)?;
        let listing = listed.into_iter().map(|entry| {
            let kind = match entry.attributes & (IS_FOLDER | IS_LINK) {
                0 => What::File,
                IS_FOLDER => What::Folder,
                _ => What::Other,
            };
            (entry.name.as_encoded_bytes().to_vec(), kind)
        });
        Ok((listing.collect(), whole))
    }

    /// The folder by a name in this one, none only when nothing has the name.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotADirectory`] for a link, a junction or a file, [`ErrorKind::InvalidInput`]
    /// for anything but one name or a name Windows would respell, or the disk's own.
    pub fn inside(&self, name: &[u8]) -> io::Result<Option<Self>> {
        let name = one_part(name)?;
        let folder = match private::open_at(&self.folder, name, FOLDER, Kind::Folder) {
            Ok(folder) => folder,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !is_real_folder(&folder)? {
            return Err(ErrorKind::NotADirectory.into());
        }
        self.by_its_name(&folder, &[name])?;
        Ok(Some(Self {
            folder,
            suits: self.suits,
            waited: AtomicU64::new(0),
        }))
    }

    /// The plain file by a name in this folder, open to read, none only when nothing has the name.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidData`] for a link or anything else that is no plain file,
    /// [`ErrorKind::InvalidInput`] for anything but one name, or as [`Self::file`].
    pub fn plain(&self, name: &[u8]) -> io::Result<Option<File>> {
        match self.to_read(one(name)?)? {
            None => Ok(None),
            Some((file, found)) if is_plain(&found) => Ok(Some(file)),
            Some(_) => Err(ErrorKind::InvalidData.into()),
        }
    }

    /// [`Self::plain`] that waits for no other program to let go of the file.
    ///
    /// # Errors
    ///
    /// As [`Self::plain`], with one that [`super::is_held`] knows while another program keeps the file
    /// to itself.
    pub fn plain_now(&self, name: &[u8]) -> io::Result<Option<File>> {
        let Some((file, found)) = self.entry(one(name)?, LIST_OR_READ | READ_CONTROL)? else {
            return Ok(None);
        };
        if !is_plain(&found) {
            return Err(ErrorKind::InvalidData.into());
        }
        on_this_computer(&found)?;
        Ok(Some(file))
    }

    /// Makes a new folder by a name in this one, with the rights this one gives. Output: it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::AlreadyExists`] when anything has the name, [`ErrorKind::InvalidInput`] for
    /// anything but one name, or as [`Self::create_private`].
    pub fn make_new(&self, name: &[u8]) -> io::Result<Self> {
        let leaf = one_part(name)?;
        self.may_change()?;
        drop(private::create_at(&self.folder, leaf, Kind::Folder)?);
        self.inside(name)?.ok_or(ErrorKind::NotFound.into())
    }

    /// What the disk says of this folder.
    ///
    /// # Errors
    ///
    /// The disk's own.
    pub fn about(&self) -> io::Result<About> {
        about(&self.folder)
    }

    /// What the disk says of what stands at a path, a link as itself, none when nothing does. It is
    /// told by the entry, not by the folder's listing, which can have older times and sizes.
    ///
    /// # Errors
    ///
    /// As [`Self::below`].
    pub fn look(&self, path: &[u8]) -> io::Result<Option<About>> {
        let found = self.entry(path, 0)?;
        found.map(|(_, found)| said(&found, None)).transpose()
    }

    /// Whether a file could be reached by its name through the folder at a path, this folder for
    /// an empty one, also when its names cannot be read. An account reaches one through every
    /// folder here, so it says yes.
    pub fn is_enterable(&self, _path: &[u8]) -> bool {
        true
    }

    /// Writes out which names this folder has, past the disk's own cache.
    ///
    /// # Errors
    ///
    /// The disk's own.
    pub fn flush(&self) -> io::Result<()> {
        private::again(&self.folder, ADD_FILE)?.sync_all()
    }

    /// As [`Self::flush`], which leaves nothing in the disk's cache here.
    ///
    /// # Errors
    ///
    /// The disk's own.
    pub fn flush_through(&self) -> io::Result<()> {
        self.flush()
    }

    /// Whether [`Self::exchange`] can be done on this system at all, which Windows cannot.
    pub fn exchanges(&self) -> bool {
        false
    }

    /// Windows exchanges no two names in one step, so nothing is moved.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for anything but one name each, and [`ErrorKind::Unsupported`]
    /// for every other call.
    pub fn exchange(&self, name: &[u8], _other: &Self, theirs: &[u8]) -> io::Result<()> {
        one_part(name)?;
        one_part(theirs)?;
        let why = "Windows exchanges no two names in one step";
        Err(io::Error::new(ErrorKind::Unsupported, why))
    }

    /// What stands at a path, a link as itself.
    ///
    /// # Errors
    ///
    /// As [`Self::below`].
    pub fn stood(&self, path: &[u8]) -> io::Result<Stood> {
        Ok(match self.entry(path, 0)? {
            None => Stood::Nothing,
            Some((_, found)) if is_folder(&found) => Stood::Folder(FOLDER_MODE),
            Some((_, found)) => Stood::Thing(mark(&found)?),
        })
    }

    /// When the file or link at a path, or what is known of it, last changed, in milliseconds
    /// since the epoch, zero when there is none.
    ///
    /// # Errors
    ///
    /// As [`Self::below`].
    pub fn changed_ms(&self, path: &[u8]) -> io::Result<u64> {
        let Some((_, found)) = self.entry(path, 0)? else {
            return Ok(0);
        };
        let (seconds, nanos) = since_1970(found.changed.max(found.written));
        let millis = seconds
            .saturating_mul(1_000)
            .saturating_add(nanos / 1_000_000);
        Ok(u64::try_from(millis).unwrap_or_default())
    }

    /// The names in the folder at a path with their file numbers, those in this folder itself
    /// for an empty path, none for no folder. A name that is not text keeps bytes that are no
    /// text either, which every other call refuses.
    ///
    /// # Errors
    ///
    /// As [`Self::below`].
    pub fn names(&self, path: &[u8]) -> io::Result<Vec<(Vec<u8>, u64)>> {
        self.names_up_to(path, usize::MAX)
    }

    /// The first names in the folder at a path as [`Self::names`] gives them. Inputs: the path
    /// and how many names are given at most.
    ///
    /// # Errors
    ///
    /// As [`Self::names`].
    pub fn names_up_to(&self, path: &[u8], most: usize) -> io::Result<Vec<(Vec<u8>, u64)>> {
        if !path.is_empty() {
            split(path)?;
        }
        let Some(folder) = self.folder(&parts(path)?)? else {
            return Ok(Vec::new());
        };
        let (listed, _) = first_of(&folder, most, &|| false)?;
        Ok(listed
            .into_iter()
            .map(|entry| (entry.name.as_encoded_bytes().to_vec(), entry.number))
            .collect())
    }

    /// The plain file at a path, open to read, none when there is none.
    ///
    /// # Errors
    ///
    /// As [`Self::below`], [`Stopped`] while another program keeps the file to itself, or
    /// [`ErrorKind::PermissionDenied`] for a file still in the cloud.
    pub fn file(&self, path: &[u8]) -> io::Result<Option<File>> {
        let found = self.to_read(path)?;
        Ok(found.and_then(|(file, found)| is_plain(&found).then_some(file)))
    }

    /// Opens what stands at a path to read it. Output: it with what the disk says of it, none when
    /// nothing does, or the error for a plain file still in the cloud.
    fn to_read(&self, path: &[u8]) -> io::Result<Option<(File, Stat)>> {
        let access = LIST_OR_READ | READ_CONTROL;
        let opened = self.patient(path, &[SHARED], || self.entry(path, access))?;
        if let Some((_, found)) = &opened
            && is_plain(found)
        {
            on_this_computer(found)?;
        }
        Ok(opened)
    }

    /// What the link or junction at a path leads to, as the disk holds it, none when there is
    /// neither.
    ///
    /// # Errors
    ///
    /// As [`Self::below`], or [`ErrorKind::InvalidData`] for a target that is not text.
    pub fn link(&self, path: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let Some((link, _)) = self.entry(path, 0)?.filter(|(_, found)| is_link(found)) else {
            return Ok(None);
        };
        let target = private::link_of(&link)?;
        target
            .map(|units| String::from_utf16(&units).map(String::into_bytes))
            .transpose()
            .map_err(|_| ErrorKind::InvalidData.into())
    }

    /// What stands at a path, open with [`Self::READ`], [`Self::WRITE`],
    /// [`Self::WRITE_AT_THE_END`] or nothing but its rights to read, none when nothing does. A link
    /// or junction is refused.
    pub(crate) fn unlinked(&self, path: &[u8], access: u32) -> io::Result<Option<File>> {
        self.may_change()?;
        let access = access | READ_CONTROL;
        let opened = self.patient(path, &[SHARED], || self.entry(path, access))?;
        if opened.as_ref().is_some_and(|(_, found)| is_link(found)) {
            let why = "a private path is a link or a junction";
            return Err(io::Error::new(ErrorKind::PermissionDenied, why));
        }
        Ok(opened.map(|(file, _)| file))
    }

    /// Refuses this folder when anybody but its owner has rights to it or to what is made in it.
    pub(crate) fn check_private(&self) -> io::Result<()> {
        private::check(&self.folder)
    }

    /// Makes a folder at a path an agent's home, which only its owner has rights to and whose
    /// list what is made in it takes.
    ///
    /// # Errors
    ///
    /// As [`Self::create_private`].
    pub(crate) fn make_home(&self, path: &[u8]) -> io::Result<()> {
        let (parent, leaf) = entry_parts(path)?;
        self.may_change()?;
        let parent = self.folder(&parent)?.ok_or(ErrorKind::NotFound)?;
        private::make_home_at(&parent, leaf).map(drop)
    }

    /// Refuses this folder when it is no agent's home: when anybody but its owner and the agent's
    /// own container has rights to it. Input: the SID of that container, or none when the agent has
    /// not started. Output: what the home passes on.
    pub(crate) fn check_home(&self, agent: Option<&[u8]>) -> io::Result<PassedOn> {
        private::passed_on_by(&self.folder, agent)
    }

    /// Makes a new empty file at a path below this folder, an agent's home. Only its owner has
    /// rights to it until it has exactly the list the home passes on, which is read once, judged
    /// and then given to the file. Nothing may change the home's list meanwhile: the agent has not
    /// started, or the caller has the turn of [`private::between_changes`]. Inputs: the path and
    /// the container as [`Self::check_home`] takes it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::PermissionDenied`] with no file left there when the home, a folder on the way
    /// or the file has other rights than the home's, or as [`Self::create_private`].
    pub(crate) fn create_in_home(&self, path: &[u8], agent: Option<&[u8]>) -> io::Result<File> {
        let passed = self.check_home(agent)?;
        let file = self.create_by(path, private::create_in_home_at)?;
        self.hand_down(&passed, path, &file, agent)?;
        Ok(file)
    }

    /// Gives a file of [`private::create_in_home_at`] the list its home passes on, then reads the
    /// home and the file again. Inputs: what the home passes on, the file's path, the file and the
    /// container as [`Self::check_home`] takes it.
    ///
    /// # Errors
    ///
    /// As [`Self::create_in_home`], with the file deleted, one that was marked read-only too.
    pub(crate) fn hand_down(
        &self,
        passed: &PassedOn,
        path: &[u8],
        file: &File,
        agent: Option<&[u8]>,
    ) -> io::Result<()> {
        let listed = private::hand_down(passed, file);
        let listed = listed.and_then(|()| self.check_in_home(path, file, agent));
        if listed.is_err() {
            let _ = private::delete_read_only(file);
        }
        listed
    }

    /// Refuses an open file when this folder is no agent's home, or when a folder on the way to the
    /// file or the file itself has another list than the home passes on now. Inputs: the file's
    /// path, the file and the container as [`Self::check_home`] takes it.
    pub(crate) fn check_in_home(
        &self,
        path: &[u8],
        file: &File,
        agent: Option<&[u8]>,
    ) -> io::Result<()> {
        let passed = self.check_home(agent)?;
        let (folders, _) = entry_parts(path)?;
        for depth in 1..=folders.len() {
            let folder = self.reached(&folders[..depth])?;
            let folder = folder.ok_or(ErrorKind::NotADirectory)?;
            private::check_handed_down(&passed, &folder)?;
        }
        private::check_handed_down(&passed, file)
    }

    /// Makes a new empty file at a path of the host's own, with the rights its folder gives.
    ///
    /// # Errors
    ///
    /// As [`Self::create_private`].
    pub fn create(&self, path: &[u8]) -> io::Result<File> {
        self.create_by(path, |parent, leaf| {
            private::create_at(parent, leaf, Kind::NotFolder)
        })
    }

    /// Would give the bytes of an open file a second file by a new name in this folder, which NTFS
    /// cannot. Inputs: the file and the name.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`], always, with nothing made.
    pub fn share(&self, _from: &File, _name: &[u8]) -> io::Result<()> {
        Err(ErrorKind::Unsupported.into())
    }

    /// Makes a new empty file at a path that only its owner has rights to.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::AlreadyExists`] for a taken path, [`ErrorKind::InvalidInput`] for a name
    /// Windows would respell, [`ErrorKind::Unsupported`] for a disk that does not suit, or the
    /// disk's own.
    pub fn create_private(&self, path: &[u8]) -> io::Result<File> {
        self.create_by(path, private::create_private_file_at)
    }

    fn create_by(
        &self,
        path: &[u8],
        create: impl Fn(&File, &OsStr) -> io::Result<File>,
    ) -> io::Result<File> {
        let (parent, leaf) = entry_parts(path)?;
        self.may_change()?;
        let parent = self.folder(&parent)?.ok_or(ErrorKind::NotFound)?;
        create(&parent, leaf)
    }

    /// The number the disk tells what stands at a path by, a link as itself.
    pub(super) fn number(&self, path: &[u8]) -> io::Result<u64> {
        let (_, found) = self.entry(path, 0)?.ok_or(ErrorKind::NotFound)?;
        number(&found)
    }

    /// Makes each folder of a path that is absent. Inputs: the path and the mode each gets,
    /// none for the usual one. One that leaves others no rights makes a folder only its owner has
    /// rights to, and any other one with the rights of the folder it is in.
    ///
    /// # Errors
    ///
    /// When something else stands in the way, or as [`Self::create_private`].
    pub fn make(&self, path: &[u8], mode: impl Fn(&[u8]) -> Option<u32>) -> io::Result<()> {
        split(path)?;
        let parts = parts(path)?;
        self.may_change()?;
        for (at, folder) in folders_of(path).chain([path]).enumerate() {
            let parent = self.folder(&parts[..at])?;
            let parent = parent.ok_or(ErrorKind::NotADirectory)?;
            let made = if mode(folder).is_some_and(|mode| mode & OTHERS == 0) {
                let list = private::list(&private::user_sid()?, true);
                private::create_folder_at(&parent, parts[at], &list)
            } else {
                private::create_at(&parent, parts[at], Kind::Folder)
            };
            match made {
                Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }

    /// Windows has no modes, and [`Self::stood`] tells one that needs no change.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`], always.
    pub fn set_mode(&self, _path: &[u8], _mode: u32) -> io::Result<()> {
        Err(ErrorKind::Unsupported.into())
    }

    /// Windows has no modes, so no folder is given one and none is left to read as unchanged.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`], always.
    pub fn touch(&self, _path: &[u8]) -> io::Result<()> {
        Err(ErrorKind::Unsupported.into())
    }

    /// Gives the owner every right to the folder at a path and to all in it, as far as the disk
    /// lets it, so that it can be removed. What the owner may already remove stays as it is.
    pub fn open_up(&self, path: &[u8]) {
        let opened = || -> io::Result<Option<Level>> {
            self.may_change()?;
            let (parent, leaf) = entry_parts(path)?;
            let Some(parent) = self.folder(&parent)? else {
                return Ok(None);
            };
            opened_up(&parent, leaf).map(Some)
        };
        let Ok(Some(top)) = opened() else {
            return;
        };
        let mut levels = vec![top];
        let mut looked_at = 0;
        while let Some(level) = levels.last_mut() {
            let Some(next) = level.left.pop() else {
                levels.pop();
                continue;
            };
            looked_at += 1;
            if looked_at > ENTRIES_MAX {
                return;
            }
            if next.attributes & (IS_FOLDER | IS_LINK) != IS_FOLDER {
                let file = private::open_at(&level.folder, &next.name, DELETE, Kind::Any);
                if file.is_err_and(|error| error.raw_os_error() == Some(NOT_ALLOWED)) {
                    let _ = private::open_up_at(&level.folder, &next.name);
                }
            } else if let Ok(inner) = opened_up(&level.folder, &next.name)
                && levels.len() < PARTS_MAX
            {
                levels.push(inner);
            }
        }
    }

    /// Renames what stands at a path to a path below another folder, whose folders are
    /// there, replacing nothing, in one step of the disk. A path is taken by a file whose name
    /// differs in letter case too.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::AlreadyExists`] for a taken path, [`Stopped`] with nothing moved while another
    /// program has the file, or a file in the folder, open, or as [`Self::create_private`].
    pub fn rename(&self, from: &[u8], other: &Self, to: &[u8]) -> io::Result<()> {
        entry_parts(from)?;
        let (into, new) = entry_parts(to)?;
        self.may_change()?;
        other.may_change()?;
        if lacks(Step::RenameNew) {
            return Err(unsupported());
        }
        let old = self.to_move(from)?;
        let into = other.folder(&into)?.ok_or(ErrorKind::NotADirectory)?;
        self.patient(from, &[NOT_ALLOWED, SHARED], || {
            private::bounded(|| private::rename(&old, &into, new, Mode::NoReplace))
        })
    }

    fn to_move(&self, path: &[u8]) -> io::Result<File> {
        let opened = self.patient(path, &[SHARED], || self.entry(path, DELETE))?;
        let (opened, _) = opened.ok_or(ErrorKind::NotFound)?;
        Ok(opened)
    }

    /// Renames a file over whatever file is at another path, in one step.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::IsADirectory`] for a folder there, [`Stopped`] with both files as they were
    /// while another program has one open, or as [`Self::create_private`].
    pub fn replace(&self, from: &[u8], to: &[u8]) -> io::Result<()> {
        entry_parts(from)?;
        let (into, new) = entry_parts(to)?;
        self.may_change()?;
        let old = self.to_move(from)?;
        let into = self.folder(&into)?.ok_or(ErrorKind::NotFound)?;
        if let Stood::Folder(_) = self.stood(to)? {
            return Err(ErrorKind::IsADirectory.into());
        }
        self.patient(to, &[NOT_ALLOWED, SHARED], || {
            private::bounded(|| private::rename(&old, &into, new, Mode::Replace))
        })
    }

    /// Gives a file that came from an agent's box the rights a new file in its folder gets, takes
    /// the box's integrity label off it, and writes it to the disk, so that the box can no longer
    /// change it. Nothing is lost by a stop part way, and the same call finishes it. A program of the
    /// box that still runs and made the file can keep a right to change its list, so the box
    /// has ended before this. Inputs: the path and the mark the file has.
    ///
    /// # Errors
    ///
    /// [`Stopped`] while another program could write to it, [`ErrorKind::PermissionDenied`] for a
    /// link, for a file with a second name or when the rights did not hold,
    /// [`ErrorKind::NotFound`] when another file stands there, or as [`Self::create_private`].
    pub fn list_again(&self, path: &[u8], ours: Mark) -> io::Result<()> {
        let (parent, leaf) = entry_parts(path)?;
        self.may_change()?;
        let (_, found) = self.entry(path, 0)?.ok_or(ErrorKind::NotFound)?;
        if !mark(&found)?.one_file(&ours) {
            return Err(ErrorKind::NotFound.into());
        }
        let parent = self.folder(&parent)?.ok_or(ErrorKind::NotFound)?;
        self.patient(path, &[SHARED], || {
            private::list_again(&parent, leaf, (found.volume, found.id))
        })
    }

    /// Removes the folder at a path when it is empty and a new one in its place would have the
    /// same rights.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::DirectoryNotEmpty`], [`ErrorKind::PermissionDenied`] for a folder with rights
    /// of its own that this host did not give it, which would be lost, [`Stopped`] while another
    /// program has it open, or as [`Self::create_private`].
    pub fn remove_empty(&self, path: &[u8]) -> io::Result<()> {
        let (above, _) = entry_parts(path)?;
        self.removed(path, |folder, found| {
            if !is_folder(found) {
                return Err(ErrorKind::NotADirectory.into());
            }
            if private::has_private_list(folder)? {
                return Ok(());
            }
            let above = self.folder(&above)?.ok_or(ErrorKind::NotFound)?;
            if private::has_own_list(folder, &above)? {
                let why = "a folder with rights of its own stays";
                return Err(io::Error::new(ErrorKind::PermissionDenied, why));
            }
            Ok(())
        })
    }

    /// Removes the file or link at a path of the host's own, a read-only one too.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::IsADirectory`] for a folder, [`Stopped`] with the file as it was while another
    /// program has it open, or as [`Self::create_private`].
    pub fn remove_own(&self, path: &[u8]) -> io::Result<()> {
        self.removed(path, |_, found| {
            if is_folder(found) {
                return Err(ErrorKind::IsADirectory.into());
            }
            Ok(())
        })
    }

    /// Removes what stands at a path when `may` lets it, and waits until its name is gone. A
    /// [`Stopped`] is only given with all as it was.
    fn removed(&self, path: &[u8], may: impl Fn(&File, &Stat) -> io::Result<()>) -> io::Result<()> {
        entry_parts(path)?;
        self.may_change()?;
        let access = DELETE | READ_CONTROL;
        let there = self.patient(path, &[SHARED], || self.entry(path, access))?;
        let (opened, found) = there.ok_or(ErrorKind::NotFound)?;
        may(&opened, &found)?;
        self.patient(path, &[NOT_ALLOWED, SHARED], || {
            private::delete_read_only(&opened)
        })?;
        drop(opened);
        let gone = (found.volume, found.id);
        let left = self.patient(path, &[NOT_ALLOWED, SHARED, LEAVING], || {
            match self.entry(path, 0)? {
                Some((_, found)) if (found.volume, found.id) == gone => {
                    Err(io::Error::from_raw_os_error(SHARED))
                }
                _ => Ok(()),
            }
        });
        left.map_err(|error| match Stopped::of(&error) {
            None => error,
            Some(_) => {
                let why = "a file was removed, and its name goes once another program closes it";
                io::Error::new(ErrorKind::ResourceBusy, why)
            }
        })
    }

    /// Removes a folder of the host's own with everything in it, a link in it as itself.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidData`] for more folders in each other or more entries than one
    /// removal goes through, [`Stopped`] while another program has a file in it open, or as
    /// [`Self::create_private`].
    pub fn remove_all_own(&self, path: &[u8]) -> io::Result<()> {
        self.emptied(path, Goes::Bounded)
    }

    /// Removes a folder of the host's own as [`Self::remove_all_own`] does, however deep the
    /// folders in it are in each other and however many entries it holds, with a bounded number
    /// of both held at once. Only for a folder nothing else adds to. A folder too deep to go down
    /// to is first moved up to the top of the one removed, where it stays when the removal stops.
    ///
    /// # Errors
    ///
    /// [`Stopped`] while another program has a file in it open, or as [`Self::create_private`].
    pub fn remove_whole_own(&self, path: &[u8]) -> io::Result<()> {
        self.emptied(path, Goes::Whole)
    }

    /// Removes the folder at a path and those in it that hold no file, and no file.
    pub fn remove_empty_all(&self, path: &[u8]) {
        let _ = self.emptied(path, Goes::Empty);
    }

    /// Removes a folder of the host's own from the innermost folder out. Windows moves nothing into
    /// a folder that is open to be deleted, so the top one of [`Goes::Whole`] is opened for that
    /// only at the end. Inputs: the path and what goes.
    fn emptied(&self, path: &[u8], goes: Goes) -> io::Result<()> {
        const TOO_MUCH: &str = "a folder holds more than one removal goes through";
        let too_much = || io::Error::new(ErrorKind::InvalidData, TOO_MUCH);
        let files = goes != Goes::Empty;
        let (parent, leaf) = entry_parts(path)?;
        self.may_change()?;
        let Some(parent) = self.folder(&parent)? else {
            return Ok(());
        };
        let down = |inside: &[u8], folder: &File, name: &OsStr, access: u32| {
            self.patient(inside, &[SHARED], || {
                level(folder, name, access, |folder| goes.listed(folder))
            })
        };
        let to_top = match goes {
            Goes::Whole => FOLDER,
            Goes::Empty | Goes::Bounded => FOLDER | DELETE,
        };
        let top = match down(path, &parent, leaf, to_top) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            top => top?,
        };
        self.by_its_name(&top.folder, &[leaf])?;
        let mut levels = vec![top];
        let mut looked_at = 0;
        let mut names = 0_u64..;
        while let Some(at) = levels.last_mut() {
            if goes == Goes::Whole && at.left.is_empty() {
                at.left = goes.listed(&at.folder)?;
            }
            let next = at.left.pop();
            let Some(next) = next else {
                let done = levels.pop().expect("the level just seen");
                let inside = shown(path, &levels, &done.name);
                let removed = if goes == Goes::Whole && levels.is_empty() {
                    self.patient(&inside, &[NOT_ALLOWED, SHARED], || {
                        private::delete_read_only(&private::again(&done.folder, DELETE)?)
                    })
                } else {
                    self.patient(&inside, &[NOT_ALLOWED, SHARED], || {
                        private::delete_read_only(&done.folder)
                    })
                };
                if files || self.waited_enough() {
                    removed?;
                }
                continue;
            };
            looked_at += 1;
            let folder = next.attributes & (IS_FOLDER | IS_LINK) == IS_FOLDER;
            let too_deep = folder && levels.len() == PARTS_MAX;
            if goes != Goes::Whole && (too_deep || looked_at > ENTRIES_MAX) {
                return Err(too_much());
            }
            let inside = shown(path, &levels, &next.name);
            if too_deep {
                let top = &levels.first().expect("the folder removed").folder;
                let at = &levels.last().expect("the level just seen").folder;
                self.lifted(&inside, at, &next.name, top, &mut names)?;
                continue;
            }
            let at = &levels.last().expect("the level just seen").folder;
            if folder {
                match down(&inside, at, &next.name, FOLDER | DELETE) {
                    Ok(inner) => levels.push(inner),
                    Err(error) if files || self.waited_enough() => return Err(error),
                    Err(_) => {}
                }
            } else if files {
                let access = DELETE | READ_ATTRIBUTES;
                let file = self.patient(&inside, &[SHARED], || {
                    private::open_at(at, &next.name, access, Kind::Any)
                })?;
                if is_folder(&private::stat(&file)?) {
                    return Err(ErrorKind::IsADirectory.into());
                }
                self.patient(&inside, &[NOT_ALLOWED, SHARED], || {
                    private::delete_read_only(&file)
                })?;
            }
        }
        Ok(())
    }

    /// Moves a folder of a removal to the top of it under a name that is not taken. Inputs: its
    /// path as [`shown`] gives it, the folder it is in, its name, the top folder and the numbers
    /// not yet tried as names.
    fn lifted(
        &self,
        inside: &[u8],
        folder: &File,
        name: &OsStr,
        top: &File,
        names: &mut impl Iterator<Item = u64>,
    ) -> io::Result<()> {
        let access = DELETE | READ_ATTRIBUTES;
        let deep = self.patient(inside, &[SHARED], || {
            private::open_at(folder, name, access, Kind::Any)
        })?;
        for number in names {
            let new = OsString::from(format!("deep-{number}"));
            let moved = self.patient(inside, &[NOT_ALLOWED, SHARED], || {
                private::bounded(|| private::rename(&deep, top, &new, Mode::NoReplace))
            });
            match moved {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                moved => return moved,
            }
        }
        unreachable!("there are more numbers than entries on a disk")
    }
}

/// Opens a folder in a held one as itself and lists it. Inputs: the held folder, the name, the
/// access and how the folder is listed.
fn level(
    folder: &File,
    name: &OsStr,
    access: u32,
    list: impl Fn(&File) -> io::Result<Vec<Listed>>,
) -> io::Result<Level> {
    let folder = private::open_at(folder, name, access, Kind::Folder)?;
    if !is_real_folder(&folder)? {
        return Err(ErrorKind::NotADirectory.into());
    }
    Ok(Level {
        left: list(&folder)?,
        folder,
        name: name.to_owned(),
    })
}

/// Opens a folder with every right to it, which its owner gives itself first when it has not.
fn opened_up(folder: &File, name: &OsStr) -> io::Result<Level> {
    let opened = || level(folder, name, EVERY_RIGHT, private::listed);
    match opened() {
        Err(error) if error.raw_os_error() == Some(NOT_ALLOWED) => {
            private::open_up_at(folder, name)?;
            opened()
        }
        opened => opened,
    }
}

/// The path of an entry of a removal, for the owner to read. Inputs: the path the removal is of,
/// the folders it is in now, the first of them that path's own, and the entry's name.
fn shown(path: &[u8], levels: &[Level], name: &OsStr) -> Vec<u8> {
    let mut shown = path.to_vec();
    let inner = levels.iter().skip(1).map(|level| level.name.as_os_str());
    let last = (!levels.is_empty()).then_some(name);
    for name in inner.chain(last) {
        shown.push(b'/');
        shown.extend_from_slice(name.as_encoded_bytes());
    }
    shown
}
