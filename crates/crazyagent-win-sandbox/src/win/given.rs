use super::acl::Local;
use super::below::{descriptor, passed_on, passed_on_to};
use super::list::{self, Fault, Found};
use super::name::dos_name;
use super::private::info;
use super::spot::Spot;
use super::turn::Files;
use super::walk::{Seen, Stopped, Visited, opened, to_list, unless_gone, walked};
use super::{BoundaryError, Words};
use crate::back::{Root, Within, goes_in, walks};
use crate::cuts::{Lets, lets};
use crate::edit::following;
use crate::handed::{self, for_creators, handed, renewed};
use crate::limit::Limit;
use crate::plan::same;
use crate::say::say;
use crate::snapshot::Snapshot;
use std::fs::File;
use std::io;
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SHARING_VIOLATION};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_TAG_INFO, FileAttributeTagInfo, READ_CONTROL,
};

/// One path whose list a start or a release changed, and how what lies below it follows.
pub(super) struct Below<'a> {
    pub(super) root: Root<'a>,
    /// The path as it was opened for that change.
    pub(super) spot: Spot,
    /// Whether what everybody has from the path follows, or what the container has alone.
    pub(super) whole: bool,
    /// Whether the agent may not start while something below the path lets it do more than the path does.
    pub(super) strict: bool,
}

/// A path with something below it whose list is to be changed still.
pub(super) struct Lacking<'a> {
    pub(super) path: &'a str,
    /// The first file or folder below it that only has to wait for a program that keeps a lock on it or holds it.
    pub(super) locked: Option<String>,
}

/// Gives all that lies below some paths what the paths pass on, as Windows does for a list that is set by
/// its path, but beside other helpers that do the same: each file or folder gets what the list of the
/// folder it is in passes on right then, while nobody else changes its list. That is for the container
/// alone ([`handed`]) or, below a path that is `whole`, for everybody ([`renewed`]). Nothing else on a list
/// changes. A path whose list takes nothing from above is left as it is with all below it, and so is what a
/// link or junction leads to. Another folder that came in the place of one of the paths is not gone into
/// and ends this. What this account may not change stays as it is and is counted in the helper's log, or
/// ends this below a path that is `strict`. Below a `whole` one that is so for what a program is deleting and is
/// not done with in time, too; the container alone gets nothing there. Inputs: the container SID, the paths, the
/// places of single files, what finds the snapshot of a guarded path and what this pass may still do. Output: the
/// paths with something below that lacks what it gets, or the refusal, also when other agents were in the way all
/// the time or the limit is reached.
pub(super) fn hand_on<'a>(
    container: &Words,
    below: &[Below<'a>],
    files: &Files,
    kept: Kept<'_>,
    limit: &mut Limit,
) -> Result<Vec<Lacking<'a>>, BoundaryError> {
    let roots: Vec<Root<'a>> = below.iter().map(|one| one.root).collect();
    let mut lacking = Vec::new();
    for walk in walks(&roots, &[]) {
        files.covers(walk[0].path);
        let of = |root: &Root<'_>| -> Vec<&Below<'_>> {
            let named = below.iter().filter(|one| same(one.root.path, root.path));
            named.collect()
        };
        let known = walk.iter().map(of).collect();
        lacking.extend(walk_on(container, &walk, known, (files, kept), limit)?);
    }
    Ok(lacking)
}

/// Finds what the shared record keeps for an open file or folder, none when no guard cut it.
pub(super) type Kept<'f> = &'f dyn Fn(&File) -> Result<Option<Snapshot>, BoundaryError>;

/// One walk of [`hand_on`]. Inputs: as there, with the roots of the walk, the first one around the others,
/// and what is known of each.
fn walk_on<'a>(
    container: &Words,
    roots: &[Root<'a>],
    below: Vec<Vec<&Below<'_>>>,
    (files, kept): (&Files, Kept<'_>),
    limit: &mut Limit,
) -> Result<Vec<Lacking<'a>>, BoundaryError> {
    assert!(below.len() == roots.len() && below.iter().all(|one| !one.is_empty()));
    let modes: Vec<(bool, bool)> = below
        .iter()
        .map(|one| {
            (
                one.iter().any(|one| one.whole),
                one.iter().any(|one| one.strict),
            )
        })
        .collect();
    let mut giving = Giving {
        sid: container.bytes(),
        files,
        kept,
        below,
        lacking: vec![false; roots.len()],
        waits: false,
        locked: vec![None; roots.len()],
        last: None,
    };
    let left = walked(roots, limit, &mut |seen| giving.visited(seen));
    for (lacks, left) in giving.lacking.iter_mut().zip(&left) {
        *lacks |= left.going;
    }
    for ((root, left), (whole, strict)) in roots.iter().zip(left).zip(modes) {
        let (count, by_guards) = (left.count, left.guarded == left.count);
        let first = left.first;
        match first {
            None => {}
            Some((_, Stopped::Busy)) => {
                return Err(BoundaryError::Refused(
                    "other agents that are starting or ending have been changing the same files \
                     all the time; start this agent again when they are done",
                ));
            }
            Some((_, Stopped::Endless)) => return Err(BoundaryError::Endless(limit.reached())),
            Some((_, Stopped::Moved)) => {
                return Err(BoundaryError::Refused(
                    "a folder of this agent was moved while the agent was starting; start it again",
                ));
            }
            Some((first, why)) if strict => {
                say(format_args!(
                    "crazyagent-win-boundary: {count} files and folders in {} may let this agent do \
                     more than it may, the first is {first} ({why})",
                    root.path
                ));
                return Err(match by_guards {
                    true => BoundaryError::Guarded(root.path.to_owned()),
                    false => BoundaryError::Kept { count, first },
                });
            }
            Some((path, why)) if whole => say(format_args!(
                "crazyagent-win-boundary: {count} files and folders in {} do not follow its access \
                 list, the first is {path} ({why})",
                root.path
            )),
            Some((path, why)) => say(format_args!(
                "crazyagent-win-boundary: {count} files and folders in {} do not let this agent \
                 in, the first is {path} ({why})",
                root.path
            )),
        }
    }
    let lacking = roots.iter().zip(giving.lacking).zip(giving.locked);
    let lacking = lacking.filter_map(|((root, lacks), locked)| {
        lacks.then_some(Lacking {
            path: root.path,
            locked,
        })
    });
    Ok(lacking.collect())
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
    kept: Kept<'f>,
    below: Vec<Vec<&'f Below<'f>>>,
    lacking: Vec<bool>,
    /// Whether the file visited last lacks the container's entry for now and may stay so.
    waits: bool,
    /// For each root the first file or folder another program keeps a lock on.
    locked: Vec<Option<String>>,
    last: Option<PassedOn>,
}

impl Giving<'_> {
    /// Hands on to one file or folder and opens a folder to be listed. A path of the plan below another one
    /// has a role of its own, so the other one's does not bound it.
    fn visited<'a>(&mut self, seen: Seen<'_, 'a>) -> Visited<'a> {
        let around = &self.below[seen.within];
        let whole = around.iter().any(|one| one.whole);
        let strict = !seen.root && around.iter().any(|one| one.strict);
        let found = match opened(seen.above, seen.name) {
            Err(Stopped::Going) if !whole => Ok(None),
            found => found,
        };
        let (held, changeable) = match found {
            Ok(Some(opened)) => opened,
            Ok(None) => return (None, None),
            Err(stopped) => return (None, Some(stopped)),
        };
        if seen.root {
            let of_root = &self.below[seen.place.root];
            let there = of_root.iter().map(|one| one.spot.is(&held));
            match there.collect::<Result<Vec<bool>, _>>() {
                Ok(there) if there.iter().all(|there| *there) => {}
                Ok(_) => return (None, Some(Stopped::Moved)),
                Err(error) => return (None, Some(error.into())),
            }
        }
        let done = if seen.top {
            Ok(true)
        } else {
            self.given(
                seen.above,
                &held,
                changeable,
                seen.may_hold,
                (whole, strict),
            )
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
        let stopped = unless_gone(seen.above, seen.name, &held, stopped);
        let waits = std::mem::take(&mut self.waits);
        let waits = waits || stopped.as_ref().is_some_and(by_a_lock);
        if waits || matches!(stopped, Some(Stopped::Fixed | Stopped::List(_))) {
            self.lacking[seen.place.root] = true;
        }
        let locked = &mut self.locked[seen.place.root];
        if locked.is_none() && waits {
            let name = dos_name(&held).map(|name| String::from_utf16_lossy(&name));
            let name = name.unwrap_or_else(|_| seen.name.display().to_string());
            let name = name.strip_prefix(r"\\?\").unwrap_or(&name).to_owned();
            say(format_args!(
                "crazyagent-win-boundary: not all in {} follows it yet: another program keeps a lock on {name}",
                self.below[seen.place.root][0].root.path
            ));
            *locked = Some(name);
        }
        let entered = entered.map(|folder| (folder, seen.place));
        (entered, stopped)
    }

    /// Hands on to one open file or folder. A look without any lock comes first, since most have all
    /// they get already at a start that goes over them again. The folder it is in is read again after the
    /// write, and the file follows once more when that one changed ([`following`]): a helper that takes an
    /// agent off the folder meanwhile comes to the file after the folder, so either it or this one sees the
    /// other's change. Inputs: the folder it is in, itself, whether its list may be changed through the handle,
    /// whether it is a folder, whether all follows that the folder it is in passes on or the container's
    /// entries alone, and whether it may not let the agent do more than that. One that may not and that only
    /// lacks the container's entry stays so while another program keeps a lock on it. Output: whether it takes anything
    /// from above, or why it may lack something or let the agent do more.
    fn given(
        &mut self,
        above: &File,
        held: &File,
        changeable: bool,
        folder: bool,
        (whole, strict): (bool, bool),
    ) -> Result<bool, Stopped> {
        let sid = self.sid.clone();
        let kept = self.kept;
        let bounded = |found: &Found, passed: &[u8]| {
            let Some(list) = found.list.as_deref().filter(|_| strict) else {
                return if strict { Err(Stopped::Open) } else { Ok(()) };
            };
            let how = (found.cut(), found.marked());
            let saved = || kept(held).map_err(drop);
            match lets(list, how, passed, &sid, saved).map_err(Fault::Unreadable)? {
                Lets::NoMore => Ok(()),
                Lets::More => Err(Stopped::Open),
                Lets::MoreByAGuard => Err(Stopped::Guarded),
            }
        };
        let follows = |found: &Found, passed: &[u8]| {
            let Some(list) = &found.list else {
                return Ok(None);
            };
            handed::follows(list, (found.cut(), found.marked()), passed, &sid, whole)
        };
        let lacks_its_own = |found: &Found, passed: &[u8]| {
            let Some(list) = found.list.as_deref().filter(|_| !found.cut()) else {
                return Ok(false);
            };
            let given = handed(list, passed, &sid)?;
            let rest = renewed(given.as_deref().unwrap_or(list), passed, found.marked())?;
            Ok::<_, &'static str>(rest.is_none())
        };
        let found = list::read(held)?;
        if !strict && (found.cut() || found.list.is_none()) {
            return Ok(!found.cut());
        }
        let passed = self.passed_to(above, held, folder, whole)?;
        let wanted = follows(&found, &passed).map_err(Fault::Unreadable)?;
        if wanted.is_none() || (strict && !changeable) {
            return bounded(&found, &passed).map(|()| !found.cut());
        }
        if !changeable {
            return Err(Stopped::Fixed);
        }
        let files = self.files;
        let written = files.alone(held, |leave| {
            following(
                || list::read(above).map_err(Stopped::from),
                || {
                    let passed = self.passed_to(above, held, folder, whole)?;
                    list::change_as_found(held, leave, |found| follows(found, &passed))?;
                    Ok(passed)
                },
            )
        });
        let passed = match written.map_err(busy)? {
            Err(stopped) if strict && by_a_lock(&stopped) => {
                let passed = self.passed_to(above, held, folder, whole)?;
                let now = list::read(held)?;
                if !lacks_its_own(&now, &passed).map_err(Fault::Unreadable)? {
                    return Err(stopped);
                }
                self.waits = true;
                passed
            }
            written => written?.ok_or(Stopped::List(Fault::ChangedMeanwhile))?,
        };
        let found = list::read(held)?;
        bounded(&found, &passed).map(|()| !found.cut())
    }

    /// What a held folder passes on to one open file or folder in it, for everybody or, when that is not
    /// asked for, at least for packages. Output: the list, or the error.
    fn passed_to(
        &mut self,
        above: &File,
        held: &File,
        folder: bool,
        whole: bool,
    ) -> Result<Vec<u8>, Stopped> {
        if !whole {
            return self.passed(above, folder).map(<[u8]>::to_vec);
        }
        let list = list::read(above)?.list;
        let by_owner = list.as_deref().map(for_creators).transpose();
        if !by_owner.map_err(Fault::Unreadable)?.unwrap_or(false) {
            return self.passed(above, folder).map(<[u8]>::to_vec);
        }
        Ok(passed_on_to(
            &descriptor(above)?,
            &descriptor(held)?,
            folder,
        )?)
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

/// Whether a list could not be changed since another program keeps a lock on the file or folder, or a folder not
/// be listed since one holds it for itself.
fn by_a_lock(stopped: &Stopped) -> bool {
    match stopped {
        Stopped::List(Fault::Windows { code, .. }) => *code == ERROR_SHARING_VIOLATION,
        Stopped::Windows(error) => {
            error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.cast_signed())
        }
        _ => false,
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
