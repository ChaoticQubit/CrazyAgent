use super::acl::Local;
use super::below::{descriptor, passed_on, passed_on_to};
use super::list::{self, Fault};
use super::private::info;
use super::spot::Spot;
use super::turn::Files;
use super::walk::{Left, Seen, Stopped, Visited, going, opened, to_list, walked};
use super::{BoundaryError, Words};
use crate::back::{Root, Within, goes_in, walks};
use crate::handed::{beyond, for_creators, handed, renewed};
use crate::limit::Limit;
use crate::plan::same;
use crate::say::say;
use std::fs::File;
use std::io;
use windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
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

/// Gives all that lies below some paths what the paths pass on, as Windows does for a list that is set by
/// its path, but beside other helpers that do the same: each file or folder gets what the list of the
/// folder it is in passes on right then, while nobody else changes its list. That is for the container
/// alone ([`handed`]) or, below a path that is `whole`, for everybody ([`renewed`]). Nothing else on a list
/// changes. A path whose list takes nothing from above is left as it is with all below it, and so is what a
/// link or junction leads to. Another folder that came in the place of one of the paths is not gone into
/// and ends this. What this account may not change stays as it is and is counted in the helper's log, or
/// ends this below a path that is `strict`. Inputs: the container SID, the paths, the places of single
/// files and what this pass may still do. Output: the paths with something below that has a list to be
/// changed still, or the refusal, also when other agents were in the way all the time or the limit is
/// reached.
pub(super) fn hand_on<'a>(
    container: &Words,
    below: &[Below<'a>],
    files: &Files,
    limit: &mut Limit,
) -> Result<Vec<&'a str>, BoundaryError> {
    let roots: Vec<Root<'a>> = below.iter().map(|one| one.root).collect();
    let mut lacking = Vec::new();
    for walk in walks(&roots, &[]) {
        let of = |root: &Root<'_>| -> Vec<&Below<'_>> {
            let named = below.iter().filter(|one| same(one.root.path, root.path));
            named.collect()
        };
        let known = walk.iter().map(of).collect();
        lacking.extend(walk_on(container, &walk, known, files, limit)?);
    }
    Ok(lacking)
}

/// One walk of [`hand_on`]. Inputs: as there, with the roots of the walk, the first one around the others,
/// and what is known of each.
fn walk_on<'a>(
    container: &Words,
    roots: &[Root<'a>],
    below: Vec<Vec<&Below<'_>>>,
    files: &Files,
    limit: &mut Limit,
) -> Result<Vec<&'a str>, BoundaryError> {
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
        below,
        lacking: vec![false; roots.len()],
        last: None,
    };
    let left = walked(roots, limit, &mut |seen| giving.visited(seen));
    for ((root, Left { count, first }), (whole, strict)) in roots.iter().zip(left).zip(modes) {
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
                return Err(BoundaryError::Kept { count, first });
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
    let lacking = roots.iter().zip(giving.lacking);
    Ok(lacking
        .filter_map(|(root, lacks)| lacks.then_some(root.path))
        .collect())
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
    below: Vec<Vec<&'f Below<'f>>>,
    lacking: Vec<bool>,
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
        if seen.root {
            let of_root = &self.below[seen.place.root];
            let there = of_root.iter().map(|one| one.spot.is(&held));
            match there.collect::<Result<Vec<bool>, _>>() {
                Ok(there) if there.iter().all(|there| *there) => {}
                Ok(_) => return (None, Some(Stopped::Moved)),
                Err(error) => return (None, Some(error.into())),
            }
        }
        let around = &self.below[seen.within];
        let done = if seen.top {
            Ok(true)
        } else if around.iter().any(|one| one.whole) {
            let strict = around.iter().any(|one| one.strict);
            self.followed(seen.above, &held, changeable, seen.may_hold, strict)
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
        let stopped = stopped.filter(|_| !going(&held));
        if matches!(stopped, Some(Stopped::Fixed | Stopped::List(_))) {
            self.lacking[seen.place.root] = true;
        }
        let entered = entered.map(|folder| (folder, seen.place));
        (entered, stopped)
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

    /// Gives one open file or folder all that the folder it is in passes on. That is read again after the
    /// write, and the file follows once more when it changed: a helper that takes an agent off the folder
    /// meanwhile comes to the file after the folder, so either it or this one sees the other's change.
    /// Inputs: those of [`Self::given`], and whether the file may not let the agent do more than the folder
    /// does. Output: whether it takes anything from above, or why it may not be as the folder says.
    fn followed(
        &mut self,
        above: &File,
        held: &File,
        changeable: bool,
        folder: bool,
        strict: bool,
    ) -> Result<bool, Stopped> {
        let found = list::read(held)?;
        if found.cut() {
            return Ok(false);
        }
        let passed = self.passed_to(above, held, folder)?;
        let marked = found.marked();
        let Some(list) = found.list else {
            return if strict { Err(Stopped::Open) } else { Ok(true) };
        };
        let sid = self.sid.clone();
        let open = |list: &[u8], passed: &[u8]| {
            let more = strict && beyond(list, passed, &sid, marked).map_err(Fault::Unreadable)?;
            if more { Err(Stopped::Open) } else { Ok(()) }
        };
        if renewed(&list, &passed, marked)
            .map_err(Fault::Unreadable)?
            .is_none()
        {
            return open(&list, &passed).map(|()| true);
        }
        if !changeable {
            open(&list, &passed)?;
            return if strict {
                Ok(true)
            } else {
                Err(Stopped::Fixed)
            };
        }
        let files = self.files;
        let (takes, passed) = files
            .alone(held, || {
                for _ in 0..LISTS_READ_MAX {
                    if list::read(held)?.cut() {
                        return Ok((false, Vec::new()));
                    }
                    let from = list::read(above)?;
                    let passed = self.passed_to(above, held, folder)?;
                    list::change_as_found(held, |found| match &found.list {
                        Some(list) if !found.cut() => renewed(list, &passed, found.marked()),
                        _ => Ok(None),
                    })?;
                    if list::read(above)? == from {
                        return Ok((true, passed));
                    }
                }
                Err(Stopped::List(Fault::ChangedMeanwhile))
            })
            .map_err(busy)??;
        if takes && let Some(list) = list::read(held)?.list {
            open(&list, &passed)?;
        }
        Ok(takes)
    }

    /// What a held folder passes on to one open file or folder in it. Output: the list, or the error.
    fn passed_to(&mut self, above: &File, held: &File, folder: bool) -> Result<Vec<u8>, Stopped> {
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
