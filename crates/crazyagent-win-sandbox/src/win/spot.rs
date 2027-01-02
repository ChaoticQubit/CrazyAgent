use super::below::{again, descriptor, passed_on_to};
use super::list::{self, Fault, Found};
use super::name::final_name;
use super::private::{self, Opens, info};
use super::walk::{self, Stopped};
use super::{BoundaryError, Words, access_list, left};
use crate::back::leads_elsewhere;
use crate::cuts::Wanted;
use crate::edit::following;
use crate::front;
use crate::handed::uncut;
use crate::held::Leave;
use crate::name::same_in_any_case;
use crate::plan::{same, within};
use crate::profile::{BoundaryProfile, Guard};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DIRECTORY, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND,
    ERROR_SHARING_VIOLATION,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_READ_ATTRIBUTES, FileAttributeTagInfo, READ_CONTROL,
};

const READS: &str = "read an access list";
pub(super) const CHANGES: &str = "change an access list";
const TRIES: u32 = 3;
const KEPT_CHANGING: BoundaryError = BoundaryError::Refused(
    "the access list of a granted folder kept changing while CrazyAgent wrote it",
);

/// One file or folder a profile names, opened once as itself. All that is done on its list goes through
/// this handle, so what comes in its place meanwhile is neither read nor changed. The folders on the way
/// from the root around it are held, too, so that none of them is moved while this is.
pub(super) struct Spot {
    held: File,
    changeable: bool,
    folder: bool,
    above: File,
    _way: Vec<File>,
}

/// What is at the end of a path.
pub(super) enum Place {
    There(Spot),
    Missing,
    /// It is a link or junction, or lies behind one below the root around it.
    Link,
}

/// Opens one path as itself. What is above it is followed but for a link an agent may have made there
/// ([`walk::above`]), and for a start any link in its project. Inputs: a plain drive path and the project's
/// folder, if a start tells it. Output: what is there, or the failed step.
pub(super) fn at(path: &str, project: Option<&str>) -> Result<Place, BoundaryError> {
    let Some((above, name)) = walk::above(path, None, project).map_err(told(path))? else {
        return Ok(Place::Missing);
    };
    opened(path, above, name, Vec::new())
}

/// Opens one path as itself only to look at its list: every link above it is followed, as the agent's own
/// open of it does. Input: a plain drive path. Output: what is there, or the failed step.
pub(super) fn looked_at(path: &str) -> Result<Place, BoundaryError> {
    let (folder, name) = path.rsplit_once('\\').expect("a path has a folder");
    let above = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(format!("{folder}\\"));
    match above {
        Ok(above) => opened(path, above, OsStr::new(name), Vec::new()),
        Err(error) if gone(&error) => Ok(Place::Missing),
        Err(error) => Err(failed(READS, path, &error)),
    }
}

fn gone(error: &io::Error) -> bool {
    const GONE: [u32; 3] = [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_DIRECTORY];
    let code = error.raw_os_error().map(i32::cast_unsigned);
    code.is_some_and(|code| GONE.contains(&code))
}

/// Opens a path in the outermost of some roots around it by one name after another from that root on, so
/// that no link or junction an agent made on the way is followed. Inputs: a plain drive path and the
/// roots. Output: as [`at`], which answers for a path in none of them.
pub(super) fn guarded(path: &str, roots: &[&str]) -> Result<Place, BoundaryError> {
    let around = roots
        .iter()
        .filter(|root| within(path, root) && !same(path, root));
    let Some(root) = around.min_by_key(|root| root.split('\\').count()) else {
        return at(path, None);
    };
    let Some((above, name)) = walk::above(root, None, None).map_err(told(path))? else {
        return Ok(Place::Missing);
    };
    let mut names: Vec<&OsStr> = path
        .split('\\')
        .skip(root.split('\\').count())
        .map(OsStr::new)
        .collect();
    let last = names.pop().expect("the path lies in the root");
    names.insert(0, name);
    let mut way = vec![above];
    for name in names {
        let folder = way.last().expect("the walk began somewhere");
        let next = walk::entry(folder, name, FILE_READ_ATTRIBUTES, Opens::ItselfLocked);
        let Some(next) = next.map_err(told(path))? else {
            return Ok(Place::Missing);
        };
        let tag: FILE_ATTRIBUTE_TAG_INFO =
            info(&next, FileAttributeTagInfo).map_err(|error| failed(READS, path, &error))?;
        if tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Ok(Place::Missing);
        }
        if leads_elsewhere(tag.FileAttributes, tag.ReparseTag) {
            return Ok(Place::Link);
        }
        way.push(next);
    }
    let above = way.pop().expect("the root is on the way");
    opened(path, above, last, way)
}

fn opened(path: &str, above: File, name: &OsStr, way: Vec<File>) -> Result<Place, BoundaryError> {
    let Some((held, changeable)) = walk::opened(&above, name).map_err(told(path))? else {
        return Ok(Place::Missing);
    };
    let tag: FILE_ATTRIBUTE_TAG_INFO =
        info(&held, FileAttributeTagInfo).map_err(|error| failed(READS, path, &error))?;
    if leads_elsewhere(tag.FileAttributes, tag.ReparseTag) {
        return Ok(Place::Link);
    }
    Ok(Place::There(Spot {
        held,
        changeable,
        folder: tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
        above,
        _way: way,
    }))
}

impl Place {
    /// What is there, none for a link, which is never given an entry.
    pub(super) fn spot(self) -> Option<Spot> {
        match self {
            Self::There(spot) => Some(spot),
            Self::Missing | Self::Link => None,
        }
    }

    /// A granted root, which must be there and be no link.
    pub(super) fn granted(self) -> Result<Spot, BoundaryError> {
        match self {
            Self::There(spot) => Ok(spot),
            Self::Missing => Err(BoundaryError::Refused("a granted folder cannot be read")),
            Self::Link => Err(BoundaryError::Refused(
                "a granted folder is a link or junction",
            )),
        }
    }
}

impl Spot {
    pub(super) const fn folder(&self) -> bool {
        self.folder
    }

    /// Whether another handle names the same file or folder.
    pub(super) fn is(&self, other: &File) -> io::Result<bool> {
        private::same(&self.held, other)
    }

    /// Takes a container off the list, and off nothing below. Inputs: leave to write it, the SID and whether the
    /// agent could write here, which takes the entry for every agent off, too. Output: Ok, or why the list may name
    /// it still.
    pub(super) fn without(
        &self,
        leave: &Leave,
        container: &Words,
        wrote: bool,
    ) -> Result<(), Stopped> {
        left::off(&self.held, self.changeable, leave, container, wrote)
    }

    /// Reads the list, without the entry a stopped walk left there for its owner ([`front::let_in`]); a path
    /// with none, which grants everyone everything, is refused. Input: the path it was opened by, for the words of
    /// a failure.
    pub(super) fn read(&self, path: &str) -> Result<(Vec<u8>, bool), BoundaryError> {
        let found = self.found(path)?;
        let list = found.list.as_deref();
        let list = bare(list.ok_or(BoundaryError::Refused(BARE))?)?;
        Ok((list, found.cut()))
    }

    fn found(&self, path: &str) -> Result<Found, BoundaryError> {
        list::read(&self.held).map_err(|fault| blamed(READS, path, fault))
    }

    /// Changes the list for what is on it right then, through the one handle. Inputs: the path it was
    /// opened by, leave to write it and the edit, which gets the list as [`Self::read`] does, whether it takes
    /// nothing from above and how many earlier tries of this call wrote one, and gives the list to write, none when
    /// it stays. Output: whether anything was written, the error of the edit, or a refusal when others kept
    /// changing the list.
    pub(super) fn change(
        &self,
        path: &str,
        leave: &Leave,
        mut edit: impl FnMut(&[u8], bool, u32) -> Result<Option<Wanted>, BoundaryError>,
    ) -> Result<bool, BoundaryError> {
        let mut writes = 0;
        for _ in 0..TRIES {
            let before = self.found(path)?;
            let (cut, marked) = (before.cut(), before.marked());
            let list = before.list.as_deref().ok_or(BoundaryError::Refused(BARE))?;
            let Some(wanted) = edit(&bare(list)?, cut, writes)? else {
                return Ok(writes > 0);
            };
            if !self.changeable {
                return Err(access_list(CHANGES, path)(ERROR_ACCESS_DENIED));
            }
            if self.found(path)? != before {
                continue;
            }
            writes += 1;
            let held = match wanted {
                Wanted::Same(list) => list::set(&self.held, leave, &list, (cut, marked)),
                Wanted::Cut(list) => list::set(&self.held, leave, &list, (true, true)),
                Wanted::Own(own) => self.own(path, leave, &own)?,
            };
            if held.map_err(|fault| blamed(CHANGES, path, fault))? {
                return Ok(true);
            }
        }
        Err(KEPT_CHANGING)
    }

    /// Gives the path some entries of its own and what the folder above passes on, and does so again when
    /// that one's list changed meanwhile.
    fn own(
        &self,
        path: &str,
        leave: &Leave,
        own: &[u8],
    ) -> Result<Result<bool, Fault>, BoundaryError> {
        let reads = |error: io::Error| failed(READS, path, &error);
        let above = again(&self.above, READ_CONTROL).map_err(reads)?;
        let listed = || list::read(&above).map_err(|fault| blamed(READS, path, fault));
        let held = following(listed, || {
            let passes = descriptor(&above).map_err(reads)?;
            let object = descriptor(&self.held).map_err(reads)?;
            let passed = passed_on_to(&passes, &object, self.folder).map_err(reads)?;
            let (list, marked) = uncut(own, &passed).map_err(BoundaryError::Refused)?;
            Ok(list::set(&self.held, leave, &list, (false, marked)))
        });
        Ok(held?.unwrap_or(Ok(false)))
    }
}

/// A list without what a walk puts first on it for a moment so that its owner may list the folder. Nobody has
/// one file while another has the turn, so an entry that is found then is from a walk that was stopped.
fn bare(list: &[u8]) -> Result<Vec<u8>, BoundaryError> {
    let user = private::user_sid().map_err(|error| failed(READS, "the folder", &error))?;
    let left = front::left_out(list, &user).map_err(BoundaryError::Refused)?;
    Ok(left.unwrap_or_else(|| list.to_vec()))
}

const BARE: &str = "a granted path has no access list";

/// Whether a path is present as the boundary counts it for a plan: a real file or folder, reached from the
/// root around it without a link or junction, the only kind it puts entries on. Inputs: a plain drive path
/// and the profile's roots. Output: true when present, also for one that cannot be looked at, which the
/// start then refuses by name.
pub(super) fn present(path: &str, roots: &[&str]) -> bool {
    !matches!(guarded(path, roots), Ok(Place::Missing | Place::Link))
}

/// Refuses, by name, a profile with a protected path that is a link or junction or lies behind one, where no
/// entry on the path itself would keep the agent off what it stands for: one in a folder the agent may write
/// in, since the agent may put something else in its place wherever it leads, and one that leads into such a
/// folder, or a hidden one into any folder the agent is granted. Input: the profile. Output: Ok, or the
/// refusal or the failed look.
pub(super) fn straight(profile: &BoundaryProfile) -> Result<(), BoundaryError> {
    let roots = profile.roots();
    for item in &profile.guarded {
        let path = item.path.as_str();
        if !matches!(guarded(path, &roots)?, Place::Link) {
            continue;
        }
        let linked = || BoundaryError::Linked(path.to_owned());
        let writes = profile.write_roots.iter().map(String::as_str);
        if writes.clone().any(|root| within(path, root)) {
            return Err(linked());
        }
        let leads = leads_to(path)?.ok_or_else(linked)?;
        let granted: Vec<&str> = match item.guard {
            Guard::ReadOnly => writes.collect(),
            Guard::Hidden => roots.clone(),
        };
        for root in granted {
            if followed(root)?.is_some_and(|root| lies_in(&leads, &root)) {
                return Err(linked());
            }
        }
    }
    Ok(())
}

/// The name of what a path behind a link leads to, or of the deepest folder there that is present. Input: the
/// path. Output: the name, none when a link on the way leads to nothing.
fn leads_to(path: &str) -> Result<Option<Vec<u16>>, BoundaryError> {
    let mut path = path;
    loop {
        if let Some(leads) = followed(path)? {
            return Ok(Some(leads));
        }
        let Some((above, _)) = path.rsplit_once('\\') else {
            return Ok(None);
        };
        if fs::symlink_metadata(path).is_ok() {
            return Ok(None);
        }
        path = above;
    }
}

/// The name of what a path leads to, every link on the way followed, none when nothing is there.
fn followed(path: &str) -> Result<Option<Vec<u16>>, BoundaryError> {
    let whole = if path.contains('\\') { "" } else { "\\" };
    let opened = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(format!("{path}{whole}"));
    match opened {
        Ok(opened) => final_name(&opened)
            .map(Some)
            .map_err(|error| failed(READS, path, &error)),
        Err(_) => Ok(None),
    }
}

/// Whether one full name is another one or lies below it.
fn lies_in(name: &[u16], around: &[u16]) -> bool {
    name.len() >= around.len()
        && same_in_any_case(&name[..around.len()], around)
        && name
            .get(around.len())
            .is_none_or(|unit| *unit == u16::from(b'\\'))
}

fn failed(step: &'static str, path: &str, error: &io::Error) -> BoundaryError {
    access_list(step, path)(error.raw_os_error().map_or(0, i32::cast_unsigned))
}

fn blamed(step: &'static str, path: &str, fault: Fault) -> BoundaryError {
    match fault {
        Fault::Windows {
            code: ERROR_SHARING_VIOLATION,
            ..
        } if step == CHANGES => BoundaryError::Locked(path.to_owned()),
        Fault::Windows { code, .. } => access_list(step, path)(code),
        Fault::Unreadable(why) => BoundaryError::Refused(why),
        Fault::ChangedMeanwhile => KEPT_CHANGING,
    }
}

/// Names a path that could not be opened. One that a program is deleting may come back as it is now.
fn told(path: &str) -> impl Fn(Stopped) -> BoundaryError + '_ {
    |stopped| match stopped {
        Stopped::Windows(error) | Stopped::Unread(error) => failed(READS, path, &error),
        Stopped::List(fault) => blamed(READS, path, fault),
        Stopped::Going => BoundaryError::Kept {
            count: 1,
            first: path.to_owned(),
        },
        Stopped::Linked(link) => BoundaryError::Astray(link),
        _ => BoundaryError::Refused("a granted folder cannot be read"),
    }
}
