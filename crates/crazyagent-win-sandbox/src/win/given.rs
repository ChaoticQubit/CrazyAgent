use super::acl::Local;
use super::below::{descriptor, passed_on};
use super::list::{self, Fault};
use super::private::info;
use super::turn::Files;
use super::walk::{ENDLESS, Left, Seen, Stopped, Visited, going, opened, to_list, walked};
use super::{BoundaryError, Words};
use crate::back::{Root, Within, goes_in};
use crate::handed::handed;
use crate::limit::Limit;
use crate::say::say;
use std::fs::File;
use std::io;
use windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_TAG_INFO, FileAttributeTagInfo, READ_CONTROL,
};

/// Gives all that lies below some roots what the roots pass on to the container, as Windows does for
/// a list that is set by its path, but for this container alone and beside other helpers that do the
/// same: each file or folder gets what the list of the folder it is in passes on right then
/// ([`handed`]), while nobody else changes its list. Nothing else on a list changes. A path whose
/// list takes nothing from above is left as it is with all below it, and so is what a link or
/// junction leads to. What this account may not change stays without the entry and is counted in the
/// helper's log. Inputs: the container SID, the roots of one walk, the first one around the others
/// and each with its own entry already, the places of single files and what this pass may still do.
/// Output: Ok, or the refusal when other agents were in the way all the time or the limit is reached.
pub(super) fn hand_on(
    container: &Words,
    roots: &[Root<'_>],
    files: &Files,
    limit: &mut Limit,
) -> Result<(), BoundaryError> {
    let mut giving = Giving {
        sid: container.bytes(),
        files,
        last: None,
    };
    let left = walked(roots, limit, &mut |seen| giving.visited(seen));
    for (root, Left { count, first }) in roots.iter().zip(left) {
        match first {
            None => {}
            Some((_, Stopped::Busy)) => {
                return Err(BoundaryError::Refused(
                    "other agents that are starting or ending have been changing the same files \
                     all the time; start this agent again when they are done",
                ));
            }
            Some((_, Stopped::Endless)) => return Err(BoundaryError::Refused(ENDLESS)),
            Some((path, why)) => say(format_args!(
                "crazyagent-win-boundary: {count} files and folders in {} do not let this agent \
                 in, the first is {path} ({why})",
                root.path
            )),
        }
    }
    Ok(())
}

/// How often a folder's list is read while others change it.
const LISTS_READ_MAX: usize = 16;

/// What one folder passes on, by its list: to a file and to a folder.
struct PassedOn {
    list: Option<Vec<u8>>,
    file: Vec<u8>,
    folder: Vec<u8>,
}

struct Giving<'f> {
    sid: Vec<u8>,
    files: &'f Files,
    last: Option<PassedOn>,
}

impl Giving<'_> {
    /// Hands on to one file or folder and opens a folder to be listed.
    fn visited<'a>(&mut self, seen: Seen<'_, 'a>) -> Visited<'a> {
        let (held, changeable) = match opened(seen.above, seen.name) {
            Ok(Some(opened)) => opened,
            Ok(None) => return (None, None),
            Err(stopped) => return (None, Some(stopped)),
        };
        let done = if seen.top {
            Ok(true)
        } else {
            self.given(seen.above, &held, changeable, seen.may_hold)
        };
        let (takes, mut stopped) = match done {
            Ok(takes) => (takes, None),
            Err(stopped) => (true, Some(stopped)),
        };
        let mut entered = None;
        if seen.may_hold && (takes || seen.root) {
            match inside(&held) {
                Ok(folder) => entered = folder,
                Err(error) => stopped = stopped.or(Some(error.into())),
            }
        }
        let entered = entered.map(|folder| (folder, seen.place));
        (entered, stopped.filter(|_| !going(&held)))
    }

    /// Hands on to one open file or folder. A look without any lock comes first, since most have all
    /// they get already at a start that goes over them again. Inputs: the folder it is in, itself,
    /// whether its list may be changed through the handle and whether it is a folder. Output: whether
    /// it takes anything from above, or why it may lack something.
    fn given(
        &mut self,
        above: &File,
        held: &File,
        changeable: bool,
        folder: bool,
    ) -> Result<bool, Stopped> {
        let found = list::read(held)?;
        if found.cut() {
            return Ok(false);
        }
        let Some(list) = found.list else {
            return Ok(true);
        };
        let sid = self.sid.clone();
        let passed = self.passed(above, folder)?;
        let lacks = handed(&list, passed, &sid).map_err(Fault::Unreadable)?;
        if lacks.is_none() {
            return Ok(true);
        }
        if !changeable {
            return Err(Stopped::Fixed);
        }
        let files = self.files;
        let given = files.alone(held, || {
            if list::read(held)?.cut() {
                return Ok(false);
            }
            let passed = self.passed(above, folder)?;
            list::change(held, |list| handed(list, passed, &sid))?;
            Ok(true)
        });
        given.map_err(busy)?
    }

    /// What a held folder passes on to a file or to a folder in it, by the list it has now. It is
    /// worked out once for each list, and again when that one changes meanwhile, up to
    /// [`LISTS_READ_MAX`] times.
    fn passed(&mut self, above: &File, folder: bool) -> Result<&[u8], Stopped> {
        let mut list = list::read(above)?.list;
        for _ in 0..LISTS_READ_MAX {
            if self.last.as_ref().is_some_and(|last| last.list == list) {
                break;
            }
            let now: Local = match descriptor(above) {
                Err(error) if grew(&error) => {
                    list = list::read(above)?.list;
                    continue;
                }
                read => read?,
            };
            let (file, folder) = (passed_on(&now, false)?, passed_on(&now, true)?);
            let after = list::read(above)?.list;
            self.last = (after == list).then_some(PassedOn { list, file, folder });
            list = after;
        }
        let last = self.last.as_ref().filter(|last| last.list == list);
        let last = last.ok_or(Stopped::List(Fault::ChangedMeanwhile))?;
        Ok(if folder { &last.folder } else { &last.file })
    }
}

/// Whether a list was not read because it grew between the look at its size and the reading.
fn grew(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_INSUFFICIENT_BUFFER.cast_signed())
}

/// Tells a file that others kept busy from one Windows gave an error for.
pub(super) fn busy(error: io::Error) -> Stopped {
    if error.kind() == io::ErrorKind::TimedOut {
        Stopped::Busy
    } else {
        Stopped::Windows(error)
    }
}

/// Opens a held folder to list it and to read its list. Output: the new handle, or none for what
/// holds nothing here.
fn inside(held: &File) -> io::Result<Option<File>> {
    let tag: FILE_ATTRIBUTE_TAG_INFO = info(held, FileAttributeTagInfo)?;
    match goes_in(tag.FileAttributes, tag.ReparseTag) {
        Within::Goes => to_list(held, READ_CONTROL).map(Some),
        Within::Ends | Within::Away => Ok(None),
    }
}
