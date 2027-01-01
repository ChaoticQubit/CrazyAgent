use super::acl::away;
use super::below::{Listed, Listing};
use super::list::Fault;
use super::private::{Call, info, nt_create, nt_open_if_there, segment};
use crate::back::{Ahead, Root};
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
    FILE_ATTRIBUTE_DIRECTORY, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO,
    FileStandardInfo, READ_CONTROL, SYNCHRONIZE, WRITE_DAC,
};

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const LOOKS: u32 = READ_CONTROL | FILE_READ_ATTRIBUTES;

/// What a walk left undone in one root: how many files and folders, and the first of them with the
/// reason.
#[derive(Default)]
pub(super) struct Left {
    pub(super) count: usize,
    pub(super) first: Option<(String, Stopped)>,
}

/// Why one file or folder was left as it is.
#[derive(Debug)]
pub(super) enum Stopped {
    /// Its list could not be changed, or not be read whole.
    List(Fault),
    /// It could not be opened or listed.
    Windows(io::Error),
    /// This account may not read its list, or not list it.
    Unread(io::Error),
    /// Its list needs a change, and this account may not make it.
    Fixed,
    /// It is a folder whose files are not on this computer until they are asked for.
    Elsewhere,
    /// The drive it is on is not there.
    Away,
    /// Other agents were starting or ending all the time. The walk ends with the first of these.
    Busy,
}

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::List(fault) => write!(f, "{fault:?}"),
            Self::Windows(error) => write!(f, "{error}"),
            Self::Unread(error) => write!(f, "its access list cannot be looked at: {error}"),
            Self::Fixed => write!(f, "this account may not change its access list"),
            Self::Elsewhere => write!(f, "its files are not on this computer"),
            Self::Away => write!(f, "its drive is not there"),
            Self::Busy => write!(f, "other agents were starting or ending all the time"),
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

/// Where a walk is: in which of its roots, whether the agent could write there, whether that root is
/// a folder made for the agent alone, and which roots may still come below.
#[derive(Clone)]
pub(super) struct Place<'a> {
    root: usize,
    pub(super) wrote: bool,
    pub(super) own: bool,
    ahead: Ahead<'a>,
}

/// One file or folder a walk comes to, still to be opened.
pub(super) struct Seen<'f, 'a> {
    /// The held folder it is in. The one around the first root is opened for its attributes alone.
    pub(super) above: &'f File,
    pub(super) name: &'f OsStr,
    pub(super) place: Place<'a>,
    /// Whether it may be a folder.
    pub(super) may_hold: bool,
    /// Whether it is a root itself.
    pub(super) root: bool,
    /// Whether it is the first root, whose folder is none of the walk's.
    pub(super) top: bool,
}

/// What a visit gives: the folder to go into, opened to be listed, with where it is, if any, and what
/// failed, if anything; neither for something that is gone.
pub(super) type Visited<'a> = (Option<(File, Place<'a>)>, Option<Stopped>);

/// What a walk does with each file and folder it comes to.
pub(super) type Visit<'v, 'a> = dyn FnMut(Seen<'_, 'a>) -> Visited<'a> + 'v;

/// A folder the walk is in: its name, its handle, its listing and the entries of the piece read last
/// that are still to come.
struct Inside<'a> {
    name: OsString,
    held: File,
    listing: Listing,
    piece: std::vec::IntoIter<Listed>,
    place: Place<'a>,
}

impl<'a> Inside<'a> {
    fn of(name: &OsStr, (held, place): (File, Place<'a>)) -> Self {
        Self {
            name: name.to_owned(),
            held,
            listing: Listing::default(),
            piece: Vec::new().into_iter(),
            place,
        }
    }

    /// The next entry, none after the last one.
    fn next(&mut self) -> io::Result<Option<Listed>> {
        loop {
            if let Some(entry) = self.piece.next() {
                return Ok(Some(entry));
            }
            match self.listing.piece(&self.held)? {
                Some(piece) => self.piece = piece.into_iter(),
                None => return Ok(None),
            }
        }
    }
}

/// Visits some roots and all that lies below them. The folder the first root is in is opened by its
/// path; from there on each thing is opened by one name in the folder it is in, so neither a link an
/// agent made nor the length of a path leads elsewhere. A root the walk does not come to, as one
/// behind a junction, is walked by its own path afterwards. What fails is counted and the rest goes
/// on, but for [`Stopped::Busy`], which ends the walk and counts for each of its roots; a folder is
/// read piece by piece. Inputs: the roots, the first one around the others, and the visit. Output:
/// what is left in each root, nothing for one that is gone.
pub(super) fn walked<'a>(roots: &[Root<'a>], visit: &mut Visit<'_, 'a>) -> Vec<Left> {
    let (mut left, met) = walked_once(roots, visit);
    assert!(left.len() == roots.len() && met.len() == roots.len());
    for (index, root) in roots.iter().enumerate().filter(|(index, _)| !met[*index]) {
        let (alone, _) = walked_once(std::slice::from_ref(root), visit);
        left[index] = alone.into_iter().next().expect("one root");
    }
    left
}

/// One walk of [`walked`]. Output: what is left in each root and which ones the walk came to.
fn walked_once<'a>(roots: &[Root<'a>], visit: &mut Visit<'_, 'a>) -> (Vec<Left>, Vec<bool>) {
    let top = roots[0];
    let mut left: Vec<Left> = roots.iter().map(|_| Left::default()).collect();
    let mut met = vec![false; roots.len()];
    met[0] = true;
    let (above, name) = match above(top.path) {
        Ok(Some(found)) => found,
        Ok(None) => return (left, met),
        Err(stopped) => {
            left[0].add(top.path, &[], None, stopped);
            return (left, met);
        }
    };
    let mut way: Vec<Inside<'a>> = Vec::new();
    let (entered, stopped) = visit(Seen {
        above: &above,
        name,
        place: Place {
            root: 0,
            wrote: top.wrote,
            own: false,
            ahead: Ahead::of(roots),
        },
        may_hold: true,
        root: true,
        top: true,
    });
    match stopped {
        Some(Stopped::Busy) => return ended(roots),
        Some(stopped) => left[0].add(top.path, &[], None, stopped),
        None => {}
    }
    way.extend(entered.map(|entered| Inside::of(name, entered)));
    while let Some(folder) = way.last_mut() {
        let entry = match folder.next() {
            Ok(Some(entry)) => entry,
            Ok(None) => {
                way.pop();
                continue;
            }
            Err(error) => {
                let root = folder.place.root;
                if !going(&folder.held) {
                    left[root].add(top.path, &way, None, error.into());
                }
                way.pop();
                continue;
            }
        };
        let (found, ahead) = folder.place.ahead.enter(&entry.name);
        let place = Place {
            root: found.unwrap_or(folder.place.root),
            wrote: folder.place.wrote || found.is_some_and(|root| roots[root].wrote),
            own: folder.place.own && found.is_none(),
            ahead,
        };
        if let Some(root) = found {
            met[root] = true;
        }
        let root = place.root;
        let (entered, stopped) = visit(Seen {
            above: &folder.held,
            name: &entry.name,
            place,
            may_hold: entry.attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
            root: found.is_some(),
            top: false,
        });
        match stopped {
            Some(Stopped::Busy) => return ended(roots),
            Some(stopped) => left[root].add(top.path, &way, Some(&entry.name), stopped),
            None => {}
        }
        way.extend(entered.map(|entered| Inside::of(&entry.name, entered)));
    }
    (left, met)
}

/// What a walk gives that other agents ended: each root has something left, and none is walked again.
fn ended(roots: &[Root<'_>]) -> (Vec<Left>, Vec<bool>) {
    let left = roots.iter().map(|root| Left {
        count: 1,
        first: Some((root.path.to_owned(), Stopped::Busy)),
    });
    (left.collect(), vec![true; roots.len()])
}

/// Opens the folder a path is in, which the agent cannot change, by its path. Input: the path.
/// Output: that folder and the last name of the path, none when the folder is gone, or why it cannot
/// be told.
pub(super) fn above(path: &str) -> Result<Option<(File, &OsStr)>, Stopped> {
    const GONE: [u32; 3] = [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_DIRECTORY];
    let (folder, name) = path.rsplit_once('\\').expect("a path has a folder");
    if away(folder) {
        return Err(Stopped::Away);
    }
    let opened = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(format!("{folder}\\"));
    match opened {
        Ok(above) => Ok(Some((above, OsStr::new(name)))),
        Err(error) => {
            let code = error.raw_os_error().map(i32::cast_unsigned);
            if code.is_some_and(|code| GONE.contains(&code)) {
                Ok(None)
            } else {
                Err(error.into())
            }
        }
    }
}

impl Left {
    /// Counts one failure and names the first. Inputs: the path the walk began at, the folders it is
    /// in, the entry it was at, none for the last folder itself, and the failure.
    fn add(&mut self, top: &str, way: &[Inside<'_>], name: Option<&OsStr>, stopped: Stopped) {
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

/// Whether an open file or folder is deleted and only its handles keep it.
pub(super) fn going(held: &File) -> bool {
    info::<FILE_STANDARD_INFO>(held, FileStandardInfo)
        .is_ok_and(|found| found.DeletePending || found.NumberOfLinks == 0)
}

/// Opens one entry of a held folder as itself to read its list, and to change it where this account
/// may. Inputs: the folder and the name. Output: the handle and whether the list may be changed
/// through it, none for an entry that is gone, or why it cannot be looked at.
pub(super) fn opened(above: &File, name: &OsStr) -> Result<Option<(File, bool)>, Stopped> {
    let units = segment(name)?;
    let ask = |access| Call {
        access,
        share: SHARE_ALL,
        disposition: FILE_OPEN,
        options: FILE_OPEN_NO_RECALL,
    };
    match nt_open_if_there(above, &units, &ask(LOOKS | WRITE_DAC)) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {}
        opened => return Ok(opened?.map(|held| (held, true))),
    }
    match nt_open_if_there(above, &units, &ask(LOOKS)) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            Err(Stopped::Unread(error))
        }
        opened => Ok(opened?.map(|held| (held, false))),
    }
}

/// Opens a held folder once more to list it. Inputs: the folder and the access beside that. Output:
/// the new handle, or the error.
pub(super) fn to_list(held: &File, beside: u32) -> io::Result<File> {
    let call = Call {
        access: FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE | beside,
        share: SHARE_ALL,
        disposition: FILE_OPEN,
        options: FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
    };
    nt_create(held, &[], &call, None)
}
