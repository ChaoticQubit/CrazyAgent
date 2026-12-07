use super::walk::Spot;
use crazyagent_win_sandbox::private::{self, Kind, Stat};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;
const FILE_ATTRIBUTE_HIDDEN: u32 = 0x0000_0002;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x0000_0004;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x0000_0020;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
const FILE_ATTRIBUTE_ENCRYPTED: u32 = 0x0000_4000;
const FILE_ATTRIBUTE_NOT_CONTENT_INDEXED: u32 = 0x0000_2000;
const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
const FILE_READ_DATA: u32 = 0x0000_0001;
const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
const FILE_ADD_FILE: u32 = 0x0000_0002;
const FILE_TRAVERSE: u32 = 0x0000_0020;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
const FILE_WRITE_ATTRIBUTES: u32 = 0x0000_0100;
const DELETE: u32 = 0x0001_0000;
const READ_CONTROL: u32 = 0x0002_0000;

/// The access a walk opens a folder with: list it, open entries under it, read its facts.
pub(super) const FOLDER_READ: u32 = FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES;

/// The access a write opens a folder with: what a walk reads, and its attributes changed.
const FOLDER_WRITE: u32 = FOLDER_READ | FILE_WRITE_ATTRIBUTES;

/// The attributes a copy of an entry keeps, the Windows twin of the permission bits.
const KEPT_ATTRIBUTES: u32 = FILE_ATTRIBUTE_READONLY
    | FILE_ATTRIBUTE_HIDDEN
    | FILE_ATTRIBUTE_SYSTEM
    | FILE_ATTRIBUTE_ARCHIVE
    | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;

/// The attributes of an entry still in the cloud, whose data an open would fetch.
const CLOUD_ATTRIBUTES: u32 =
    FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_OFFLINE;

/// The 100-nanosecond ticks from 1601, where Windows counts time from, to 1970.
const TICKS_TO_1970: i64 = 116_444_736_000_000_000;

/// The 100-nanosecond ticks in one second.
const TICKS_PER_SECOND: i64 = 10_000_000;

/// What tells an entry left as it was from one changed or replaced between a move's check
/// of its copy and the delete of its source: its volume, file id, size and last write time
/// ([`Stamp::same_entry`]), and its change time, which alone moves for a same-size rewrite
/// with its last write time put back or a new file given a freed id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stamp {
    device: u64,
    inode: u64,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    /// Tells whether the entry was last modified or changed less than `window` before
    /// `now`, or after it. Such a stamp proves nothing: a file system that stamps from a
    /// coarse clock gives a later same-size write the same times. Inputs: the time of the
    /// check and the window. Output: the answer.
    pub(super) fn modified_since(&self, now: std::time::SystemTime, window: Duration) -> bool {
        const SECOND_NS: i128 = 1_000_000_000;
        let Ok(now) = now.duration_since(std::time::UNIX_EPOCH) else {
            return true;
        };
        let (now, window) = (now.as_nanos() as i128, window.as_nanos() as i128);
        assert!(now >= 0 && window >= 0);
        [self.modified, self.changed]
            .iter()
            .any(|&(seconds, nanos)| {
                i128::from(seconds) * SECOND_NS + i128::from(nanos) + window > now
            })
    }

    /// Tells whether this stamp names the entry `checked` stamped, with the size and last
    /// write time it had then: every field but the change time equal. Input: the stamp the
    /// check saw. Output: the answer.
    pub(super) fn same_entry(&self, checked: &Self) -> bool {
        (self.device, self.inode, self.bytes, self.modified)
            == (
                checked.device,
                checked.inode,
                checked.bytes,
                checked.modified,
            )
    }
}

/// What a copy, a refill or the walk that makes a tree writable met when an entry it listed
/// was no longer the one it opened: replaced, or swapped for a reparse point. It rides
/// inside an `io::Error`, so the refusal can name it.
#[derive(Debug)]
pub(super) struct EntrySwapped;

impl std::fmt::Display for EntrySwapped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an entry was replaced while the walk ran")
    }
}

impl std::error::Error for EntrySwapped {}

/// The error for an entry replaced while a walk ran. Output: an `io::Error` holding
/// [`EntrySwapped`].
pub(super) fn swapped() -> io::Error {
    io::Error::other(EntrySwapped)
}

/// Whether an error is [`swapped`]'s. Input: the error. Output: the answer.
pub(super) fn is_swapped(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<EntrySwapped>())
}

/// A refusal this layer names itself, with the `home_` code the walk reports for it, such
/// as a name Windows would change or refuse. It rides inside an `io::Error`, the twin of
/// [`EntrySwapped`], so the refusal keeps its own code.
#[derive(Debug)]
pub(super) struct Refused(&'static str);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Refused {}

/// The error for a refusal with its own code. Input: the code, a `home_` code. Output: an
/// `io::Error` holding [`Refused`].
pub(super) fn refusal(code: &'static str) -> io::Error {
    assert!(code.starts_with("home_"), "a refusal code is a home_ code");
    io::Error::other(Refused(code))
}

/// The code a [`refusal`]'s error carries. Input: the error. Output: the code, or None for
/// any other error.
pub(super) fn refusal_code(error: &io::Error) -> Option<&'static str> {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<Refused>())
        .map(|refused| refused.0)
}

/// Refuses a name Windows would change or refuse as one plain name, before anything is
/// made or renamed at it. Input: the name. Output: Ok, or the [`refusal`]
/// `home_copy_name_refused`.
fn plain_name(name: &OsStr) -> io::Result<()> {
    let plain = name
        .to_str()
        .is_some_and(|text| !crazyagent_win_sandbox::name::refused(text));
    if plain {
        Ok(())
    } else {
        Err(refusal("home_copy_name_refused"))
    }
}

/// Refuses an open file or folder that holds a named stream, data a copy would drop.
/// Input: the handle. Output: Ok, or the [`refusal`] `home_copy_named_stream`.
pub(super) fn no_named_stream(opened: &File) -> io::Result<()> {
    if private::has_named_stream(opened)? {
        Err(refusal("home_copy_named_stream"))
    } else {
        Ok(())
    }
}

/// Opens the entry `name` in an open folder as itself, the one place this layer opens an
/// entry, so a test build counts each open of the fake's cloud entry.
/// Inputs: the folder, the name, the access and the kind wanted. Output: the handle, or the
/// I/O error.
fn open_entry(folder: &File, name: &OsStr, access: u32, kind: Kind) -> io::Result<File> {
    #[cfg(test)]
    fake::opened(name);
    private::open_at(folder, name, access, kind)
}

/// Turns an open's error for an entry of the wrong kind, a file where a folder was wanted
/// or the other way round, into [`swapped`]. Input: the error. Output: it, or [`swapped`].
fn met_link(error: io::Error) -> io::Error {
    if matches!(
        error.kind(),
        io::ErrorKind::NotADirectory | io::ErrorKind::IsADirectory
    ) {
        swapped()
    } else {
        error
    }
}

/// Opens the real folder `name` in an open folder as itself, refusing a reparse point.
/// Inputs: the folder, the name and the access. Output: the folder, or the I/O error,
/// [`swapped`] for a reparse point or not a folder.
fn folder_at(folder: &File, name: &OsStr, access: u32) -> io::Result<File> {
    let opened = open_entry(folder, name, access, Kind::Folder).map_err(met_link)?;
    if Entry(private::stat(&opened)?).is_link() {
        return Err(swapped());
    }
    Ok(opened)
}

/// Opens the folder `below` a tree's root one plain name at a time, each part a real
/// folder. Inputs: the tree and the names below it (empty for the root, which gives a
/// second handle on it). Output: the folder, or the I/O error, `InvalidInput` for a part
/// that is not a plain name.
fn open_below(root: &Tree, below: &Path) -> io::Result<File> {
    let mut opened = root.folder.0.try_clone()?;
    for part in below.components() {
        let std::path::Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        opened = folder_at(&opened, name, FOLDER_READ)?;
    }
    Ok(opened)
}

/// The plain names of a path below a tree's root. Input: the path. Output: them, or
/// `InvalidInput` for a part that is not a plain name.
fn plain_parts(below: &Path) -> io::Result<Vec<&OsStr>> {
    below
        .components()
        .map(|part| match part {
            std::path::Component::Normal(name) => Ok(name),
            _ => Err(io::ErrorKind::InvalidInput.into()),
        })
        .collect()
}

/// Opens the regular file `name` in an open folder for a check or a copy to read, only when
/// it is the file `seen` describes. Inputs: the folder, the name and its facts. Output: the
/// file, or the I/O error, [`swapped`] for another entry.
fn file_at(folder: &File, name: &OsStr, seen: &Entry) -> io::Result<File> {
    let access = FILE_READ_DATA | FILE_READ_ATTRIBUTES;
    let file = open_entry(folder, name, access, Kind::NotFolder).map_err(met_link)?;
    same_as(&file, seen)?;
    Ok(file)
}

/// The names in an open folder, `.` and `..` left out, read whole from its handle, each
/// entry the listing shows as still in the cloud refused before anything opens it. Input:
/// the folder. Output: the names, each or the [`refusal`] `home_cloud_not_downloaded`,
/// or the I/O error.
fn listed(folder: &File) -> io::Result<impl Iterator<Item = io::Result<OsString>>> {
    Ok(private::names(folder)?
        .into_iter()
        .map(|(name, attributes)| {
            #[cfg(test)]
            let attributes = attributes | fake::attributes(&name);
            if attributes & CLOUD_ATTRIBUTES == 0 {
                Ok(name)
            } else {
                Err(refusal("home_cloud_not_downloaded"))
            }
        }))
}

/// Clears the readonly attribute of an open entry when it has it, so its removal is not
/// refused for it; every other attribute stays. Inputs: the handle, opened with
/// write-attributes access, and its facts. Output: Ok, or the I/O error.
fn clear_readonly(opened: &File, entry: &Entry) -> io::Result<()> {
    if entry.0.attributes & FILE_ATTRIBUTE_READONLY == 0 {
        return Ok(());
    }
    private::clear_read_only(opened)
}

/// Removes the entry `name` in an open folder through a handle opened as itself, a reparse
/// point removed as itself and never followed; the name goes when that handle closes.
/// Inputs: the folder, the name and whether a real folder is wanted there. Output: Ok, or
/// the I/O error, `NotADirectory` or `IsADirectory` for an entry of the other kind.
fn remove_at(folder: &File, name: &OsStr, folder_wanted: bool) -> io::Result<()> {
    let access = FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | DELETE;
    let opened = open_entry(folder, name, access, Kind::Any)?;
    let entry = Entry(private::stat(&opened)?);
    match (entry.is_dir(), folder_wanted) {
        (false, true) => return Err(io::ErrorKind::NotADirectory.into()),
        (true, false) => return Err(io::ErrorKind::IsADirectory.into()),
        _ => {}
    }
    clear_readonly(&opened, &entry)?;
    private::delete(&opened)
}

/// Renames the entry `from` in an open folder to `to` in the open folder `into`, through a
/// handle opened as itself, never over an entry already at `to`. Inputs: both folders and
/// both names. Output: Ok, or the I/O error, `AlreadyExists` when `to` is taken, the
/// [`refusal`] `home_copy_name_refused` for a `to` Windows refuses as one plain name.
fn rename_at(folder: &File, from: &OsStr, into: &File, to: &OsStr) -> io::Result<()> {
    plain_name(to)?;
    let opened = open_entry(folder, from, DELETE | FILE_READ_ATTRIBUTES, Kind::Any)?;
    private::rename(&opened, into, to, private::Mode::NoReplace)
}

/// The facts of `name` in an open folder, read through a handle opened as itself, a
/// reparse point not followed. Inputs: the folder and the name. Output: them, or the I/O
/// error.
fn entry_at(folder: &File, name: &OsStr) -> io::Result<Entry> {
    let opened = open_entry(folder, name, FILE_READ_ATTRIBUTES, Kind::Any)?;
    Ok(Entry(private::stat(&opened)?))
}

/// Checks that an opened entry is the one its facts described, by volume and file id.
/// Inputs: the open entry and the facts. Output: Ok, or [`swapped`].
fn same_as(opened: &File, seen: &Entry) -> io::Result<()> {
    let now = private::stat(opened)?;
    if (now.volume, now.id) == (seen.0.volume, seen.0.id) {
        Ok(())
    } else {
        Err(swapped())
    }
}

/// Converts a Windows time to the Unix seconds and nanoseconds a [`Stamp`] keeps. Input:
/// the ticks since 1601. Output: the seconds and nanoseconds since 1970.
fn unix_time(ticks: i64) -> (i64, i64) {
    let since = ticks.saturating_sub(TICKS_TO_1970);
    (
        since.div_euclid(TICKS_PER_SECOND),
        since.rem_euclid(TICKS_PER_SECOND) * 100,
    )
}

/// An entry's own facts, read through a handle opened as itself under its held parent, a
/// reparse point never followed. Windows: the sandbox's stat of that handle.
#[derive(Clone)]
pub(super) struct Entry(Stat);

impl Entry {
    /// Whether the entry is a folder, a reparse point never one. Output: the answer.
    pub(super) fn is_dir(&self) -> bool {
        self.0.attributes & FILE_ATTRIBUTE_DIRECTORY != 0 && !self.is_link()
    }

    /// Whether the entry is a file, neither a folder nor a reparse point. Output: the answer.
    pub(super) fn is_file(&self) -> bool {
        self.0.attributes & FILE_ATTRIBUTE_DIRECTORY == 0 && !self.is_link()
    }

    /// Whether the entry is a reparse point of any kind: a junction, a symbolic link, a
    /// mount point or a cloud placeholder. Output: the answer.
    pub(super) fn is_link(&self) -> bool {
        self.0.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || self.0.reparse_tag != 0
    }

    /// The entry's size in bytes. Output: it.
    pub(super) fn len(&self) -> u64 {
        self.0.len
    }

    /// Whether `copy` holds the attributes a copy of this entry keeps. Input: the copy.
    /// Output: the answer.
    pub(super) fn copied_to(&self, copy: &Self) -> bool {
        self.0.attributes & KEPT_ATTRIBUTES == copy.0.attributes & KEPT_ATTRIBUTES
    }

    /// Whether two entries are of one kind: both reparse points, both folders, or both
    /// files. Input: the other. Output: the answer.
    pub(super) fn same_kind(&self, other: &Self) -> bool {
        (self.is_link(), self.is_dir()) == (other.is_link(), other.is_dir())
    }

    /// The entry's volume serial number and 64-bit file id, which name it however its times
    /// move. Output: them, or None for an id that needs all 128 bits, as on ReFS.
    pub(super) fn id(&self) -> Option<(u64, u64)> {
        let (low, high) = self.0.id.split_at(8);
        if high.iter().any(|byte| *byte != 0) {
            return None;
        }
        let mut bytes = [0; 8];
        bytes.copy_from_slice(low);
        Some((self.0.volume, u64::from_le_bytes(bytes)))
    }

    /// The entry's stamp: volume, file id, size, last write and change times. Output: it,
    /// or None for an id that needs all 128 bits.
    pub(super) fn stamp(&self) -> Option<Stamp> {
        let (device, inode) = self.id()?;
        Some(Stamp {
            device,
            inode,
            bytes: self.0.len,
            modified: unix_time(self.0.written),
            changed: unix_time(self.0.changed),
        })
    }

    /// Whether the entry is still in the cloud, marked recall-on-open, recall-on-data-access
    /// or offline. Output: the answer.
    pub(super) fn dataless(&self) -> bool {
        self.0.attributes & CLOUD_ATTRIBUTES != 0
    }
}

/// A folder a walk works under, opened once: every entry below it is opened through it.
/// Windows: the open folder and its path. Every handle a walk reads, writes or removes
/// through comes from the held one; the path is opened again only by [`Tree::flush_last`].
pub(crate) struct Tree {
    folder: TargetFolder,
    path: PathBuf,
}

impl std::fmt::Debug for Tree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tree")
    }
}

impl Tree {
    /// Takes a folder a caller holds open, through a duplicate of its handle, so the walk
    /// stays in the held folder even when its path names another entry now. Inputs: the
    /// open folder and its path. Output: the tree, or the I/O error.
    pub(crate) fn held(folder: &File, path: &Path) -> io::Result<Self> {
        Ok(Self {
            folder: TargetFolder(folder.try_clone()?),
            path: path.to_path_buf(),
        })
    }

    /// Opens the real folder `name` in this one as itself with write-attributes access,
    /// never through a reparse point. Input: the name. Output: the tree, or the I/O error,
    /// [`swapped`] for a reparse point or not a folder.
    pub(super) fn below(&self, name: &OsStr) -> io::Result<Self> {
        Ok(Self {
            folder: TargetFolder(folder_at(&self.folder.0, name, FOLDER_WRITE)?),
            path: self.path.join(name),
        })
    }

    /// Makes the new folder `name` in this one with the access list of the folder at `source`
    /// as its own, read before anything is made; the tree holds the folder it made, never
    /// opened by its name. Inputs: the name, the spot and the open folder it must still hold.
    /// Output: the tree, or the I/O error, also for a source with no list, [`swapped`] for
    /// another folder at the spot.
    pub(super) fn make_like(
        &self,
        name: &OsStr,
        source: Spot<'_>,
        from: &Self,
    ) -> io::Result<Self> {
        plain_name(name)?;
        let access = READ_CONTROL | FOLDER_READ;
        let top = folder_at(&source.folder.folder.0, source.name, access)?;
        if !private::same(&top, &from.folder.0)? {
            return Err(swapped());
        }
        let list = private::facts(&top)?
            .list
            .ok_or_else(|| io::Error::other("a copied folder has no access list"))?;
        let made = private::create_folder_at(&self.folder.0, name, &list)?;
        Ok(Self {
            folder: TargetFolder(made),
            path: self.path.join(name),
        })
    }

    /// The tree's path. Output: it.
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// The tree's own folder. Output: it.
    pub(super) fn folder(&self) -> &TargetFolder {
        &self.folder
    }

    /// Puts the tree's own folder on disk. A flush needs write access, which the held handle
    /// lacks, so the folder is opened at its path for this alone. Output: Ok, or the I/O
    /// error.
    pub(super) fn flush_last(&self) -> io::Result<()> {
        private::sync_folder(&self.path)
    }

    /// Clears the readonly attribute of the tree's own folder, its other attributes kept.
    /// Output: Ok, or the I/O error.
    pub(super) fn writable(&self) -> io::Result<()> {
        let own = TargetFolder::open(self, Path::new(""))?;
        clear_readonly(&own.0, &own.own()?)
    }
}

/// What a folder of a tree being written holds at one name, a reparse point not followed:
/// nothing, a real folder, or anything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Held {
    Nothing,
    Folder,
    Other,
}

/// A folder a copy or its check reads, opened from the tree's root one plain name at a time
/// as itself and checked to be the folder its listing showed. Windows: the open folder,
/// each entry opened relative to it.
pub(super) struct SourceFolder(File);

impl SourceFolder {
    /// Opens the folder `below` a copy's root and checks it is the folder `seen` describes.
    /// Inputs: the root, the plain names below it (empty for the root itself) and the
    /// folder's facts from its listing. Output: the folder, or the I/O error, also for a
    /// folder replaced since it was listed, or the [`refusal`] `home_copy_named_stream`
    /// for a folder that holds a named stream.
    pub(super) fn open(root: &Tree, below: &Path, seen: &Entry) -> io::Result<Self> {
        let folder = open_below(root, below)?;
        same_as(&folder, seen)?;
        no_named_stream(&folder)?;
        Ok(Self(folder))
    }

    /// The facts of `name` in this folder, a reparse point not followed. Output: them, or
    /// the I/O error.
    pub(super) fn entry(&self, name: &OsStr) -> io::Result<Entry> {
        entry_at(&self.0, name)
    }

    /// Opens the file `name` in this folder for a check to read, only when it is the file
    /// `seen` describes. Output: the file, or the I/O error, [`swapped`] for another entry.
    pub(super) fn open_file(&self, name: &OsStr, seen: &Entry) -> io::Result<File> {
        file_at(&self.0, name, seen)
    }

    /// The names in the folder, `.` and `..` left out, read whole from its handle. Output:
    /// the names, or the I/O error.
    pub(super) fn names(&self) -> io::Result<impl Iterator<Item = io::Result<OsString>>> {
        listed(&self.0)
    }

    /// Reads the link `name` in this folder. Windows copies no reparse point, so this
    /// always fails. Output: the [`refusal`] `home_copy_link_point`.
    pub(super) fn read_link(&self, _name: &OsStr) -> io::Result<PathBuf> {
        Err(refusal("home_copy_link_point"))
    }

    /// Copies the file `name` in this folder, the file `seen` describes, to a new file of
    /// the same name in `into`, never over an entry there: its bytes, then the attributes a
    /// copy keeps. A copy that fails after the create deletes its new file through its own
    /// handle. Inputs: the name, its facts and the folder to write in. Output: Ok, or the
    /// I/O error, `AlreadyExists` when anything holds the name in `into`, or a [`refusal`]
    /// before anything is made: `home_copy_name_refused` for a name Windows refuses,
    /// `home_copy_encrypted` for a file its listing or its open handle shows encrypted,
    /// `home_copy_named_stream` for a file with a named stream.
    pub(super) fn copy_file(
        &self,
        name: &OsStr,
        seen: &Entry,
        into: &TargetFolder,
    ) -> io::Result<()> {
        plain_name(name)?;
        if seen.0.attributes & FILE_ATTRIBUTE_ENCRYPTED != 0 {
            return Err(refusal("home_copy_encrypted"));
        }
        let mut source = file_at(&self.0, name, seen)?;
        if private::stat(&source)?.attributes & FILE_ATTRIBUTE_ENCRYPTED != 0 {
            return Err(refusal("home_copy_encrypted"));
        }
        no_named_stream(&source)?;
        let mut written = private::create_at(&into.0, name, Kind::NotFolder)?;
        let copied = io::copy(&mut source, &mut written)
            .and_then(|_| private::set_basic(&written, seen.0.attributes & KEPT_ATTRIBUTES, 0, 0))
            .and_then(|()| written.sync_all());
        if let Err(error) = copied {
            let _ = private::delete(&written);
            return Err(error);
        }
        Ok(())
    }
}

/// A folder a copy or a refill writes in, or the walk that makes a tree writable opens up,
/// opened from the tree's root one plain name at a time as itself, so a folder swapped for
/// a reparse point is refused, never written in. Windows: the open folder, each entry made
/// or changed relative to it.
pub(super) struct TargetFolder(File);

impl TargetFolder {
    /// Opens the folder `below` a tree's root, its last part with write-attributes access;
    /// the root itself is a duplicate of the tree's handle, never opened at its path.
    /// Inputs: the root and the plain names below it (empty for the root itself). Output:
    /// the folder, or the I/O error, [`swapped`] when a part is a reparse point or not a
    /// folder now.
    pub(super) fn open(root: &Tree, below: &Path) -> io::Result<Self> {
        let parts = plain_parts(below)?;
        let Some((last, above)) = parts.split_last() else {
            return Ok(Self(root.folder.0.try_clone()?));
        };
        let mut parent = root.folder.0.try_clone()?;
        for name in above {
            parent = folder_at(&parent, name, FOLDER_READ)?;
        }
        Ok(Self(folder_at(&parent, last, FOLDER_WRITE)?))
    }

    /// The facts of `name` in this folder, a reparse point not followed. Output: them, or
    /// the I/O error.
    pub(super) fn entry(&self, name: &OsStr) -> io::Result<Entry> {
        entry_at(&self.0, name)
    }

    /// Reads the link `name` in this folder. Windows copies no reparse point, so this
    /// always fails. Output: the [`refusal`] `home_copy_link_point`.
    pub(super) fn read_link(&self, _name: &OsStr) -> io::Result<PathBuf> {
        Err(refusal("home_copy_link_point"))
    }

    /// Opens the file `name` in this folder for a check to read, only when it is the file
    /// `seen` describes. Output: the file, or the I/O error, [`swapped`] for another entry.
    pub(super) fn open_file(&self, name: &OsStr, seen: &Entry) -> io::Result<File> {
        file_at(&self.0, name, seen)
    }

    /// Puts the folder `name` in this folder on disk. A file was put there as the copy wrote
    /// it, since a flush needs the handle that wrote it. Inputs: the name and its facts.
    /// Output: Ok, or the I/O error, [`swapped`] for another folder there.
    pub(super) fn flush(&self, name: &OsStr, seen: &Entry) -> io::Result<()> {
        if !seen.is_dir() {
            return Ok(());
        }
        let folder = folder_at(&self.0, name, FOLDER_READ | FILE_ADD_FILE)?;
        same_as(&folder, seen)?;
        folder.sync_all()
    }

    /// Removes the file or reparse point `name` in this folder through a handle of its own,
    /// opened as itself, its readonly attribute cleared first. Output: Ok, or the I/O
    /// error, `IsADirectory` for a real folder.
    pub(super) fn remove_file(&self, name: &OsStr) -> io::Result<()> {
        remove_at(&self.0, name, false)
    }

    /// Removes the empty real folder `name` in this folder through a handle of its own,
    /// opened as itself, its readonly attribute cleared first. Output: Ok, or the I/O
    /// error, `NotADirectory` for anything else there.
    pub(super) fn remove_folder(&self, name: &OsStr) -> io::Result<()> {
        remove_at(&self.0, name, true)
    }

    /// Renames `from` in this folder to `to` in it, never over an entry already at `to`.
    /// Output: Ok, or the I/O error, `AlreadyExists` when `to` is taken.
    pub(super) fn rename(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        rename_at(&self.0, from, &self.0, to)
    }

    /// Renames `from` in this folder to `to` in the folder `into`, never over an entry
    /// already at `to`. Inputs: both names and the other folder. Output: Ok, or the I/O
    /// error, `AlreadyExists` when `to` is taken.
    pub(super) fn rename_to(
        &self,
        from: &OsStr,
        into: &TargetFolder,
        to: &OsStr,
    ) -> io::Result<()> {
        rename_at(&self.0, from, &into.0, to)
    }

    /// The names in the folder, `.` and `..` left out. Output: the names, or the I/O error.
    pub(super) fn names(&self) -> io::Result<impl Iterator<Item = io::Result<OsString>>> {
        listed(&self.0)
    }

    /// What holds `name` in this folder, a reparse point not followed. Input: the name.
    /// Output: the answer, or the I/O error.
    pub(super) fn holds(&self, name: &OsStr) -> io::Result<Held> {
        match entry_at(&self.0, name) {
            Ok(entry) if entry.is_dir() => Ok(Held::Folder),
            Ok(_) => Ok(Held::Other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Held::Nothing),
            Err(error) => Err(error),
        }
    }

    /// Makes the folder `name` in this folder, never over an entry there; it takes the
    /// folder's inherited access list. Input: the name. Output: Ok, or the I/O error,
    /// `AlreadyExists` when anything holds the name, the [`refusal`]
    /// `home_copy_name_refused` for a name Windows refuses.
    pub(super) fn make_folder(&self, name: &OsStr) -> io::Result<()> {
        plain_name(name)?;
        private::create_at(&self.0, name, Kind::Folder).map(drop)
    }

    /// Makes `name` in this folder the same link as `_original`. Windows copies no reparse
    /// point, so this always fails. Inputs: the name, the original and its target. Output:
    /// the [`refusal`] `home_copy_link_point`.
    pub(super) fn make_link(
        &self,
        _name: &OsStr,
        _original: &Path,
        _target: PathBuf,
    ) -> io::Result<()> {
        Err(refusal("home_copy_link_point"))
    }

    /// The folder's own facts, read through its handle. Output: them, or the I/O error.
    pub(super) fn own(&self) -> io::Result<Entry> {
        Ok(Entry(private::stat(&self.0)?))
    }

    /// Gives the folder itself the attributes a copy keeps from `wanted`, through its
    /// handle, its times left as they are. Input: the entry whose attributes it takes.
    /// Output: Ok, or the I/O error.
    pub(super) fn set_mode(&self, wanted: &Entry) -> io::Result<()> {
        private::set_basic(&self.0, wanted.0.attributes & KEPT_ATTRIBUTES, 0, 0)
    }

    /// Clears the readonly attribute of the folder `name` in this folder, through a handle
    /// opened as itself and checked to be the folder its facts were read from. Input: the
    /// name. Output: true once a folder was opened up, false for a reparse point or
    /// anything else there, or the I/O error, [`swapped`] for a folder replaced meanwhile.
    pub(super) fn open_up(&self, name: &OsStr) -> io::Result<bool> {
        let seen = entry_at(&self.0, name)?;
        if !seen.is_dir() {
            return Ok(false);
        }
        let folder = folder_at(&self.0, name, FOLDER_WRITE)?;
        same_as(&folder, &seen)?;
        clear_readonly(&folder, &Entry(private::stat(&folder)?))?;
        Ok(true)
    }
}

/// The cloud entry rows make, in a test build only: one name this thread's listings read as
/// carrying the cloud attributes, and how many times an entry of that name was opened.
#[cfg(test)]
pub(crate) mod fake {
    use std::cell::{Cell, RefCell};
    use std::ffi::{OsStr, OsString};

    thread_local! {
        static CLOUD: RefCell<Option<OsString>> = const { RefCell::new(None) };
        static OPENS: Cell<u32> = const { Cell::new(0) };
    }

    /// Makes this thread's listings read the entry `name` as in the cloud. Input: the name.
    /// Output: none.
    pub(crate) fn in_cloud(name: &str) {
        CLOUD.with(|cloud| *cloud.borrow_mut() = Some(OsString::from(name)));
    }

    /// How many times this thread opened an entry of the name the row put in the cloud.
    /// Output: the count.
    pub(crate) fn opens() -> u32 {
        OPENS.with(Cell::get)
    }

    /// The cloud attributes a listing reads for `name`: one of them for the name the row
    /// put in the cloud, none for any other. Input: the name. Output: the attributes.
    pub(super) fn attributes(name: &OsStr) -> u32 {
        if CLOUD.with(|cloud| cloud.borrow().as_deref() == Some(name)) {
            super::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        } else {
            0
        }
    }

    /// Counts an open of `name` when it is the name the row put in the cloud. Input: the
    /// name. Output: none.
    pub(super) fn opened(name: &OsStr) {
        if CLOUD.with(|cloud| cloud.borrow().as_deref() == Some(name)) {
            OPENS.with(|opens| opens.set(opens.get() + 1));
        }
    }
}
