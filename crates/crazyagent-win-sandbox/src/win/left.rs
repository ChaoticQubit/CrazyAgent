use super::Words;
use super::below::{Listed, listed};
use super::list::{self, Fault};
use super::private::{Call, info, nt_create, segment, user_sid};
use crate::dacl::without_any;
use crate::private;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_NO_RECALL, FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows_sys::Win32::Foundation::{ERROR_DIRECTORY, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FileAttributeTagInfo, READ_CONTROL, SYNCHRONIZE, WRITE_DAC,
};

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const SHAPE: u32 = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;

/// What still names the container after [`clear`]: how many files and folders, and the first of
/// them with the reason.
#[derive(Default)]
pub(super) struct Left {
    pub(super) count: usize,
    pub(super) first: Option<(String, Stopped)>,
}

/// Why the container was not taken off one file or folder.
#[derive(Debug)]
pub(super) enum Stopped {
    List(Fault),
    Windows(io::Error),
}

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::List(fault) => write!(f, "{fault:?}"),
            Self::Windows(error) => write!(f, "{error}"),
        }
    }
}

impl From<io::Error> for Stopped {
    fn from(error: io::Error) -> Self {
        Self::Windows(error)
    }
}

impl From<Fault> for Stopped {
    fn from(fault: Fault) -> Self {
        Self::List(fault)
    }
}

/// A folder the walk is in: its name, its handle and the entries still to come.
struct Inside {
    name: OsString,
    held: File,
    entries: std::vec::IntoIter<Listed>,
}

/// Takes every access entry that names the container off a path and off all that lies below it,
/// whoever wrote the entry and however it came there. The folder the path is in is opened by its
/// path; from there on each list is changed through a handle of its own, opened by one name in the
/// folder it is in, so neither a link the agent made nor the length of a path leads elsewhere: a link
/// or junction loses its own entries and is not entered. A folder its owner may not list is opened up
/// for the listing; it stays so when the container was on it, and has its list back when not. What
/// fails is counted and the rest goes on. Inputs: the path and the container SID. Output: what is
/// left, nothing for a path that is gone.
pub(super) fn clear(path: &str, container: &Words) -> Left {
    let sid = container.bytes();
    let mut left = Left::default();
    let (above, name) = path.rsplit_once('\\').expect("a path has a folder");
    let above = match top(above) {
        Ok(above) => above,
        Err(error) => {
            let stopped = (!gone(&error)).then_some(Stopped::Windows(error));
            left.add(path, &[], None, stopped);
            return left;
        }
    };
    let mut way: Vec<Inside> = Vec::new();
    let (entered, stopped) = taken_off(&above, OsStr::new(name), true, &sid);
    left.add(path, &way, None, stopped);
    way.extend(entered);
    while let Some(folder) = way.last_mut() {
        let Some(entry) = folder.entries.next() else {
            way.pop();
            continue;
        };
        let may_hold = entry.attributes & SHAPE == FILE_ATTRIBUTE_DIRECTORY;
        let (entered, stopped) = taken_off(&folder.held, &entry.name, may_hold, &sid);
        left.add(path, &way, Some(&entry.name), stopped);
        way.extend(entered);
    }
    left
}

/// Opens the folder a path is in, which the agent cannot change, by its path. Input: that folder,
/// the top of a drive without its backslash. Output: the folder, or the Windows error.
fn top(folder: &str) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(format!("{folder}\\"))
}

/// Whether an open failed because nothing is there, or no folder is on the way to it.
fn gone(error: &io::Error) -> bool {
    const GONE: [u32; 3] = [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_DIRECTORY];
    let code = error.raw_os_error().map(i32::cast_unsigned);
    code.is_some_and(|code| GONE.contains(&code))
}

impl Left {
    /// Counts one failure, if there is one, and names the first. Inputs: the path the walk began at,
    /// the folders it is in, the entry it was at, none for the path itself, and the failure.
    fn add(&mut self, top: &str, way: &[Inside], name: Option<&OsStr>, stopped: Option<Stopped>) {
        let Some(stopped) = stopped else { return };
        self.count += 1;
        if self.first.is_none() {
            let folders = way.iter().skip(1).map(|folder| folder.name.as_os_str());
            let mut place = top.to_owned();
            for part in folders.chain(name) {
                place.push('\\');
                place.push_str(&part.to_string_lossy());
            }
            self.first = Some((place, stopped));
        }
    }
}

/// Takes the container off one entry of a held folder and, when the entry is a real folder, lists
/// it. Inputs: the folder, the entry's name, whether it may be a folder and the SID. Output: the
/// folder to go into, if any, and what failed, if anything; neither for an entry that is gone.
fn taken_off(
    above: &File,
    name: &OsStr,
    may_hold: bool,
    sid: &[u8],
) -> (Option<Inside>, Option<Stopped>) {
    let held = match opened(above, name) {
        Ok(held) => held,
        Err(error) => {
            let stopped = (!gone(&error)).then_some(Stopped::Windows(error));
            return (None, stopped);
        }
    };
    let changed = list::change(&held, |list| without_any(list, sid));
    let named = !matches!(changed, Ok(false));
    let stopped = changed.err().map(Stopped::from);
    if !may_hold {
        return (None, stopped);
    }
    let name = name.to_owned();
    match entries(&held, named) {
        Ok(None) => (None, stopped),
        Ok(Some((held, entries))) => {
            let entries = entries.into_iter();
            let inside = Inside {
                name,
                held,
                entries,
            };
            (Some(inside), stopped)
        }
        Err(error) => (None, stopped.or(Some(error))),
    }
}

/// Opens one entry of a held folder as itself, to read and change its list, which its owner may
/// always do. Inputs: the folder and the name. Output: the handle, or the Windows error.
fn opened(above: &File, name: &OsStr) -> io::Result<File> {
    let call = Call {
        access: READ_CONTROL | WRITE_DAC | FILE_READ_ATTRIBUTES,
        share: SHARE_ALL,
        disposition: FILE_OPEN,
        options: FILE_OPEN_NO_RECALL,
    };
    nt_create(above, &segment(name)?, &call, None)
}

/// Lists a held folder. When its owner may not, the folder has the private list while it is opened
/// for that, and keeps it if the container was `named` on it. Output: the folder opened to list it
/// and its entries, none for an entry that is no real folder, or what failed.
fn entries(held: &File, named: bool) -> Result<Option<(File, Vec<Listed>)>, Stopped> {
    let tag: FILE_ATTRIBUTE_TAG_INFO = info(held, FileAttributeTagInfo)?;
    if tag.FileAttributes & SHAPE != FILE_ATTRIBUTE_DIRECTORY {
        return Ok(None);
    }
    let call = Call {
        access: FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        share: SHARE_ALL,
        disposition: FILE_OPEN,
        options: FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
    };
    let folder = match nt_create(held, &[], &call, None) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            let before = list::read(held)?.list;
            let own = private::list(&user_sid()?, true);
            list::change(held, |_| Ok(Some(own.clone())))?;
            let folder = nt_create(held, &[], &call, None);
            if let Some(before) = before.filter(|_| !named) {
                list::change(held, |_| Ok(Some(before.clone())))?;
            }
            folder?
        }
        folder => folder?,
    };
    let entries = listed(&folder)?;
    Ok(Some((folder, entries)))
}
