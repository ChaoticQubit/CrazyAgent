use super::Words;
use super::below::{Listed, Listing, passed_on_by};
use super::list::{self, Fault};
use super::private::{Call, info, nt_create, nt_open_if_there, segment, user_sid};
use crate::back::{Ahead, Reach, Root, Within, goes_in};
use crate::private;
use std::cell::Cell;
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
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_STANDARD_INFO, FileAttributeTagInfo, FileStandardInfo, READ_CONTROL,
    SYNCHRONIZE, WRITE_DAC,
};

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const LOOKS: u32 = READ_CONTROL | FILE_READ_ATTRIBUTES;

/// What may still let agents in after [`clear`]: how many files and folders, and the first of them
/// with the reason.
#[derive(Default)]
pub(super) struct Left {
    pub(super) count: usize,
    pub(super) first: Option<(String, Stopped)>,
}

/// Why one file or folder may still let an agent in.
#[derive(Debug)]
pub(super) enum Stopped {
    /// Its list could not be changed, or not be read whole.
    List(Fault),
    /// It could not be opened or listed.
    Windows(io::Error),
    /// This account may not read its list, or not list it.
    Unread(io::Error),
    /// Its list names the agent, and this account may not change it.
    Fixed,
    /// It is a folder whose files are not on this computer until they are asked for.
    Elsewhere,
    /// The drive it is on is not there.
    Away,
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
struct Place<'a> {
    root: usize,
    wrote: bool,
    own: bool,
    ahead: Ahead<'a>,
}

/// A folder the walk is in: its name, its handle, its listing and the entries of the piece read last
/// that are still to come.
struct Inside<'a> {
    name: OsString,
    held: File,
    listing: Listing,
    piece: std::vec::IntoIter<Listed>,
    place: Place<'a>,
}

impl Inside<'_> {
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

/// Takes back what [`Reach`] names from a folder or file, from all that lies below it and from the
/// roots in it, whoever wrote the entries and however they came there. The folder the first root is
/// in is opened by its path; from there on each list is changed through a handle of its own, opened
/// by one name in the folder it is in, so neither a link the agent made nor the length of a path
/// leads elsewhere: a link or junction loses its own entries and is not gone into. A root the walk
/// does not come to, as one behind a junction, is walked by its own path afterwards. Nothing above a
/// change is changed with it. Where the agent could write, a list that cannot be looked at counts as
/// left, and one that is missing, which lets everyone in, is given again in the agent's own folder
/// and counts elsewhere. What fails is counted and the rest goes on; a folder is read piece by
/// piece. Inputs: the roots, the first one around the others, and the container SID. Output: what is
/// left in each root, nothing for one that is gone.
pub(super) fn clear(roots: &[Root<'_>], container: &Words) -> Vec<Left> {
    let sid = container.bytes();
    let (mut left, met) = walked(roots, &sid);
    assert!(left.len() == roots.len() && met.len() == roots.len());
    for (index, root) in roots.iter().enumerate().filter(|(index, _)| !met[*index]) {
        let (alone, _) = walked(std::slice::from_ref(root), &sid);
        left[index] = alone.into_iter().next().expect("one root");
    }
    left
}

/// Takes the container off one folder alone: what is below keeps what it inherited from it. Inputs:
/// the folder's path and the container SID. Output: Ok, also for a folder that is gone, or why it may
/// name the container still.
pub(super) fn alone(path: &str, container: &Words) -> Result<(), Stopped> {
    let (folder, name) = path.rsplit_once('\\').expect("a path has a folder");
    let Some(above) = above(folder)? else {
        return Ok(());
    };
    let Some((held, changeable)) = opened(&above, OsStr::new(name))? else {
        return Ok(());
    };
    let reach = Reach {
        container: &container.bytes(),
        wrote: false,
        own: false,
    };
    taken_off(&held, changeable, true, &reach).map(|_| ())
}

/// One walk of [`clear`]. Output: what is left in each root and which ones the walk came to.
fn walked(roots: &[Root<'_>], sid: &[u8]) -> (Vec<Left>, Vec<bool>) {
    let top = roots[0];
    let mut left: Vec<Left> = roots.iter().map(|_| Left::default()).collect();
    let mut met = vec![false; roots.len()];
    met[0] = true;
    let (folder, name) = top.path.rsplit_once('\\').expect("a path has a folder");
    let above = match above(folder) {
        Ok(Some(above)) => above,
        Ok(None) => return (left, met),
        Err(stopped) => {
            left[0].add(top.path, &[], None, stopped);
            return (left, met);
        }
    };
    let first = Place {
        root: 0,
        wrote: top.wrote,
        own: false,
        ahead: Ahead::of(roots),
    };
    let mut way: Vec<Inside<'_>> = Vec::new();
    match visited(&above, OsStr::new(name), first, true, true, sid) {
        (entered, None) => way.extend(entered),
        (entered, Some(stopped)) => {
            left[0].add(top.path, &[], None, stopped);
            way.extend(entered);
        }
    }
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
        let (root, folders) = (place.root, entry.attributes & FILE_ATTRIBUTE_DIRECTORY != 0);
        let (entered, stopped) = visited(
            &folder.held,
            &entry.name,
            place,
            folders,
            found.is_some(),
            sid,
        );
        if let Some(stopped) = stopped {
            left[root].add(top.path, &way, Some(&entry.name), stopped);
        }
        way.extend(entered);
    }
    (left, met)
}

/// Opens the folder a path is in, which the agent cannot change, by its path. Input: that folder,
/// the top of a drive without its backslash. Output: the folder, none when it is gone, or why it
/// cannot be told.
fn above(folder: &str) -> Result<Option<File>, Stopped> {
    const GONE: [u32; 3] = [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_DIRECTORY];
    if super::acl::away(folder) {
        return Err(Stopped::Away);
    }
    let opened = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(format!("{folder}\\"));
    match opened {
        Ok(above) => Ok(Some(above)),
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
fn going(held: &File) -> bool {
    info::<FILE_STANDARD_INFO>(held, FileStandardInfo)
        .is_ok_and(|found| found.DeletePending || found.NumberOfLinks == 0)
}

/// Takes back what is named on one entry of a held folder and, when the entry is a folder that holds
/// something here, opens it to be listed. Inputs: the folder, the entry's name, where it is, whether
/// it may be a folder, whether it is a root itself and the SID. Output: the folder to go into, if
/// any, and what failed, if anything; neither for an entry that is gone.
fn visited<'a>(
    above: &File,
    name: &OsStr,
    mut place: Place<'a>,
    may_hold: bool,
    root: bool,
    sid: &[u8],
) -> (Option<Inside<'a>>, Option<Stopped>) {
    let (held, changeable) = match opened(above, name) {
        Ok(Some(opened)) => opened,
        Ok(None) => return (None, None),
        Err(Stopped::Unread(_)) if !place.wrote => return (None, None),
        Err(stopped) => return (None, Some(stopped)),
    };
    let reach = Reach {
        container: sid,
        wrote: place.wrote,
        own: place.own,
    };
    let taken = taken_off(&held, changeable, may_hold, &reach);
    let named = !matches!(taken, Ok(false));
    let mut stopped = taken.err();
    let mut entered = None;
    if may_hold {
        if root && place.wrote {
            place.own = passed_on_by(&held, None).is_ok();
        }
        match to_list(&held, changeable, named, place.wrote) {
            Ok(folder) => entered = folder,
            Err(error) => stopped = stopped.or(Some(error)),
        }
    }
    let inside = entered.map(|held| Inside {
        name: name.to_owned(),
        held,
        listing: Listing::default(),
        piece: Vec::new().into_iter(),
        place,
    });
    (inside, stopped.filter(|_| !going(&held)))
}

/// Opens one entry of a held folder as itself to read its list, and to change it where this account
/// may. Inputs: the folder and the name. Output: the handle and whether the list may be changed
/// through it, none for an entry that is gone, or why it cannot be looked at.
fn opened(above: &File, name: &OsStr) -> Result<Option<(File, bool)>, Stopped> {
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

/// Takes back what is named on the list of one held file or folder. Inputs: the handle, whether the
/// list may be changed through it, whether it may be a folder and what is taken back. Output:
/// whether anything was named, or why something may be still.
fn taken_off(
    held: &File,
    changeable: bool,
    folder: bool,
    reach: &Reach<'_>,
) -> Result<bool, Stopped> {
    let names = if reach.own {
        info::<FILE_STANDARD_INFO>(held, FileStandardInfo)?.NumberOfLinks
    } else {
        1
    };
    let listed = Cell::new(false);
    let changed = if changeable {
        list::change(held, |list| {
            listed.set(true);
            reach.without(list, names)
        })?
    } else {
        let found = list::read(held)?.list;
        listed.set(found.is_some());
        let named = found.map(|list| reach.without(&list, names));
        if named
            .transpose()
            .map_err(Fault::Unreadable)?
            .flatten()
            .is_some()
        {
            return Err(Stopped::Fixed);
        }
        false
    };
    if listed.get() || !reach.wrote {
        return Ok(changed);
    }
    if !changeable || !reach.own {
        return Err(Stopped::List(Fault::Unreadable(
            "it has none, which lets everyone in",
        )));
    }
    list::give(held, &private::list(&user_sid()?, folder))?;
    Ok(true)
}

/// Opens a held folder to be listed. When its owner may not list one the agent could write in, it
/// has the private list while it is opened for that, and keeps it if the container was `named` on it.
/// Inputs: the folder, whether its list may be changed through the handle, `named` and whether the
/// agent could write there. Output: the folder opened to list it, none for what holds nothing here
/// and for a folder of the owner's that its owner may not list, or what failed.
fn to_list(
    held: &File,
    changeable: bool,
    named: bool,
    wrote: bool,
) -> Result<Option<File>, Stopped> {
    let tag: FILE_ATTRIBUTE_TAG_INFO = info(held, FileAttributeTagInfo)?;
    match goes_in(tag.FileAttributes, tag.ReparseTag) {
        Within::Goes => {}
        Within::Away if wrote => return Err(Stopped::Elsewhere),
        Within::Ends | Within::Away => return Ok(None),
    }
    let call = Call {
        access: FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        share: SHARE_ALL,
        disposition: FILE_OPEN,
        options: FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
    };
    match nt_create(held, &[], &call, None) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            if !wrote {
                return Ok(None);
            }
            if !changeable {
                return Err(Stopped::Unread(error));
            }
        }
        folder => return Ok(Some(folder?)),
    }
    let before = list::read(held)?.list;
    let own = private::list(&user_sid()?, true);
    list::change(held, |_| Ok(Some(own.clone())))?;
    let folder = nt_create(held, &[], &call, None);
    if let Some(before) = before.filter(|_| !named) {
        list::change(held, |_| Ok(Some(before.clone())))?;
    }
    Ok(Some(folder?))
}
