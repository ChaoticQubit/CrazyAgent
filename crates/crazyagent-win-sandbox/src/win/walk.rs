use super::acl::away;
use super::below::{Listed, Listing, reparse_data};
use super::bounded::{ANSWER_WAIT, BETWEEN, waited, waits};
use super::list::{self, Fault};
use super::private::{Call, Opens, info, nt_create, nt_tried, same, segment, there};
use super::{failing, held_up};
use crate::back::{Ahead, Root, leads_elsewhere};
use crate::limit::{Limit, WAITS_MAX};
use crate::name::{Leads, leads};
use crate::plan::{same as path_same, within};
use crate::ways::open_to_agents;
use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::rc::Rc;
use std::time::Instant;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_NO_RECALL, FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_CANT_RESOLVE_FILENAME, ERROR_SHARING_VIOLATION,
    STATUS_DELETE_PENDING,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_STANDARD_INFO, FileAttributeTagInfo, FileStandardInfo, READ_CONTROL,
    SYNCHRONIZE, WRITE_DAC,
};

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const LOOKS: u32 = READ_CONTROL | FILE_READ_ATTRIBUTES;

/// What the walks of one pass may do in all.
pub(super) fn limit() -> Limit {
    if failing("endless") {
        return Limit::of(100, WAITS_MAX);
    }
    Limit::default()
}

/// What a walk left undone in one root: how many files and folders, and the first of them with the
/// reason.
#[derive(Default)]
pub(super) struct Left {
    pub(super) count: usize,
    pub(super) first: Option<(String, Stopped)>,
    /// The first of them that a later walk may do ([`Stopped::passes`]).
    pub(super) later: Option<String>,
    /// How many of them let the agent do more only since another agent guards them.
    pub(super) guarded: usize,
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
    /// The walk came to its limit. It ends with the first of these.
    Endless,
    /// It is not the folder that was there when the start looked at it.
    Moved,
    /// It lets the agent do more than it may.
    Open,
    /// It does so only since another agent guards it.
    Guarded,
    /// A program is deleting it, and may still take that back.
    Going,
    /// The folder told is a link on the way to it that an agent may have put there.
    Linked(String),
}

impl Stopped {
    /// Whether a later walk may do what this one did not: a program is deleting the file or folder, keeps a lock
    /// on it or holds it for itself, or the list kept changing or was not written this time. A list this account
    /// may not change, and one that cannot be read, stay as they are.
    pub(super) fn passes(&self) -> bool {
        match self {
            Self::Going | Self::List(Fault::ChangedMeanwhile) => true,
            Self::List(Fault::Windows { code, .. }) => *code != ERROR_ACCESS_DENIED,
            _ => self.by_a_lock(),
        }
    }

    /// Whether a list could not be changed since another program keeps a lock on the file or folder, or a folder
    /// not be listed since one holds it for itself.
    pub(super) fn by_a_lock(&self) -> bool {
        match self {
            Self::List(Fault::Windows { code, .. }) => *code == ERROR_SHARING_VIOLATION,
            Self::Windows(error) => {
                error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.cast_signed())
            }
            _ => false,
        }
    }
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
            Self::Endless => write!(f, "going through its files came to no end"),
            Self::Moved => write!(f, "another folder came in its place meanwhile"),
            Self::Open => write!(f, "it lets this agent do more than it may"),
            Self::Guarded => write!(
                f,
                "another agent protects it, and it lets this agent do more than it may"
            ),
            Self::Going => write!(f, "a program is deleting it and has not finished"),
            Self::Linked(link) => {
                write!(
                    f,
                    "{link}, on the way to it, is a link an agent may have made"
                )
            }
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
    pub(super) root: usize,
    pub(super) wrote: bool,
    pub(super) own: bool,
    ahead: Ahead<'a>,
}

/// One file or folder a walk comes to, still to be opened.
#[derive(Clone)]
pub(super) struct Seen<'f, 'a> {
    /// The held folder it is in. The one around the first root is opened for its attributes alone.
    pub(super) above: &'f Rc<File>,
    pub(super) name: &'f OsStr,
    pub(super) place: Place<'a>,
    /// The root the folder it is in belongs to, its own one for the first root.
    pub(super) within: usize,
    /// Whether it may be a folder.
    pub(super) may_hold: bool,
    /// Whether it is a root itself.
    pub(super) root: bool,
    /// Whether it is the first root, whose folder is none of the walk's.
    pub(super) top: bool,
}

/// What a visit gives: the folder to go into, opened to be listed, with where it is, if any, and what
/// failed, if anything; neither for something that is gone. What a program is deleting ([`Stopped::Going`]) is
/// visited again at the end.
pub(super) type Visited<'a> = (Option<(File, Place<'a>)>, Option<Stopped>);

/// What a walk does with each file and folder it comes to.
pub(super) type Visit<'v, 'a> = dyn FnMut(Seen<'_, 'a>) -> Visited<'a> + 'v;

/// A folder the walk is in: its name, its handle, its listing and the entries of the piece read last
/// that are still to come, and how many came.
struct Inside<'a> {
    name: OsString,
    entries: u64,
    held: Rc<File>,
    listing: Listing,
    piece: std::vec::IntoIter<Listed>,
    place: Place<'a>,
}

impl<'a> Inside<'a> {
    fn of(name: &OsStr, (held, place): (File, Place<'a>)) -> Self {
        Self {
            name: name.to_owned(),
            entries: 0,
            held: Rc::new(held),
            listing: Listing::default(),
            piece: Vec::new().into_iter(),
            place,
        }
    }

    /// The next entry, none after the last one.
    fn next(&mut self) -> io::Result<Option<Listed>> {
        loop {
            if let Some(entry) = self.piece.next() {
                self.entries += 1;
                return Ok(Some(entry));
            }
            match self.listing.piece(&self.held)? {
                Some(piece) => self.piece = piece.into_iter(),
                None => return Ok(None),
            }
        }
    }
}

/// Something a program was deleting when the walk came to it: what was seen, its path and the first root of
/// that walk among all.
struct Going<'a> {
    above: Rc<File>,
    name: OsString,
    path: String,
    place: Place<'a>,
    within: usize,
    may_hold: bool,
    root: bool,
    top: bool,
    of: usize,
}

impl<'a> Going<'a> {
    fn seen(&self) -> Seen<'_, 'a> {
        Seen {
            above: &self.above,
            name: &self.name,
            place: self.place.clone(),
            within: self.within,
            may_hold: self.may_hold,
            root: self.root,
            top: self.top,
        }
    }
}

/// Visits some roots and all that lies below them. The folder the first root is in is opened as [`above`]
/// does; from there on each thing is opened by one name in the folder it is in, so neither a link an
/// agent made nor the length of a path leads elsewhere. A root the walk does not come to, as one
/// behind a junction, is walked by its own path afterwards, but not through a link below a root the agent
/// wrote in: what was there is done with where the agent moved it. What a program is deleting when the walk
/// comes to it is visited again when all else is done ([`Pass::again`]). What fails is counted and the rest
/// goes on, but for [`Stopped::Busy`] and the limit, which end the walk and count for each of its roots; a
/// folder is read piece by piece. The limit takes note of the folder that holds the most. Inputs: the
/// roots, the first one around the others, what the pass may still do and the visit. Output: what is left
/// in each root, nothing for one that is gone.
pub(super) fn walked<'a>(
    roots: &[Root<'a>],
    limit: &mut Limit,
    visit: &mut Visit<'_, 'a>,
) -> Vec<Left> {
    let mut before = waited();
    let mut visit = |seen: Seen<'_, 'a>| {
        let now = waited();
        limit.waited(now.saturating_sub(before));
        before = now;
        if !limit.goes_on() {
            return (None, Some(Stopped::Endless));
        }
        visit(seen)
    };
    let mut pass = Pass {
        most: (String::new(), 0),
        going: VecDeque::new(),
        visit: &mut visit,
    };
    let (mut left, met) = pass.once(roots, 0, None);
    assert!(left.len() == roots.len() && met.len() == roots.len());
    for (index, root) in roots.iter().enumerate().filter(|(index, _)| !met[*index]) {
        let around = |one: &&Root<'a>| {
            one.wrote && within(root.path, one.path) && !path_same(root.path, one.path)
        };
        let wrote = roots.iter().find(around).map(|one| one.path);
        let (alone, _) = pass.once(std::slice::from_ref(root), index, wrote);
        left[index] = alone.into_iter().next().expect("one root");
    }
    pass.again(roots, &mut left);
    let (path, entries) = pass.most;
    limit.held(entries, || path);
    left
}

/// The walks of one [`walked`]: the folder that held the most so far, what is to be visited again and the
/// visit.
struct Pass<'p, 'v, 'a> {
    most: (String, u64),
    going: VecDeque<Going<'a>>,
    visit: &'p mut Visit<'v, 'a>,
}

impl<'a> Pass<'_, '_, 'a> {
    /// One walk. Inputs: the roots, which one of all the first of them is and the path no link below is
    /// followed to them, if any. Output: what is left in each root and which ones the walk came to.
    fn once(
        &mut self,
        roots: &[Root<'a>],
        of: usize,
        wrote: Option<&str>,
    ) -> (Vec<Left>, Vec<bool>) {
        let top = roots[0];
        let mut left: Vec<Left> = roots.iter().map(|_| Left::default()).collect();
        let mut met = vec![false; roots.len()];
        met[0] = true;
        let (above, name) = match above(top.path, wrote, None) {
            Ok(Some((above, name))) => (Rc::new(above), name),
            Ok(None) => return (left, met),
            Err(stopped) => {
                left[0].add(stopped, || top.path.to_owned());
                return (left, met);
            }
        };
        let before = self.going.len();
        let seen = Seen {
            above: &above,
            name,
            place: Place {
                root: 0,
                wrote: top.wrote,
                own: false,
                ahead: Ahead::of(roots),
            },
            within: 0,
            may_hold: true,
            root: true,
            top: true,
        };
        let (entered, stopped) = self.visited(seen, of, || top.path.to_owned());
        let ends = match stopped {
            Some(Stopped::Busy) => Some(Ends::Busy),
            Some(Stopped::Endless) => Some(Ends::Endless),
            stopped => {
                if let Some(stopped) = stopped {
                    left[0].add(stopped, || top.path.to_owned());
                }
                let way = entered.map(|entered| Inside::of(name, entered));
                self.below(way, (top.path, &above), (roots, of), &mut left, &mut met)
            }
        };
        match ends {
            None => (left, met),
            Some(ends) => {
                self.going.truncate(before);
                (ends.each(roots), vec![true; roots.len()])
            }
        }
    }

    /// Visits all that lies below one folder. Inputs: the folder, its path and the folder it is in, the roots
    /// of this walk and which one of all the first of them is, what is left in each and which ones the walk
    /// came to. Output: what ended the walk, none when it came to its end.
    fn below(
        &mut self,
        folder: Option<Inside<'a>>,
        (top, above): (&str, &File),
        (roots, of): (&[Root<'a>], usize),
        left: &mut [Left],
        met: &mut [bool],
    ) -> Option<Ends> {
        let mut way: Vec<Inside<'a>> = folder.into_iter().collect();
        while let Some(folder) = way.last_mut() {
            let entry = match folder.next() {
                Ok(Some(entry)) => entry,
                Ok(None) => {
                    fuller(&mut self.most, top, &way);
                    way.pop();
                    continue;
                }
                Err(error) => {
                    let root = folder.place.root;
                    let around = way.iter().rev().nth(1);
                    let around = around.map_or(above, |around| &around.held);
                    let folder = way.last().expect("the walk is in a folder");
                    if !in_deletion(&folder.held) && !gone(around, &folder.name, &folder.held) {
                        left[root].add(error.into(), || path_to(top, &way, None));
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
            let held = Rc::clone(&folder.held);
            let seen = Seen {
                above: &held,
                name: &entry.name,
                place,
                within: folder.place.root,
                may_hold: entry.attributes & FILE_ATTRIBUTE_DIRECTORY != 0,
                root: found.is_some(),
                top: false,
            };
            let path = || path_to(top, &way, Some(&entry.name));
            let (entered, stopped) = self.visited(seen, of, path);
            match stopped {
                Some(Stopped::Busy) => return Some(Ends::Busy),
                Some(Stopped::Endless) => {
                    while !way.is_empty() {
                        fuller(&mut self.most, top, &way);
                        way.pop();
                    }
                    return Some(Ends::Endless);
                }
                Some(stopped) => left[root].add(stopped, path),
                None => {}
            }
            way.extend(entered.map(|entered| Inside::of(&entry.name, entered)));
        }
        None
    }

    /// Visits one file or folder and keeps it for the end when a program is deleting it. Inputs: what is seen,
    /// which root of all the first one of its walk is and its path. Output: as of a visit.
    fn visited(
        &mut self,
        seen: Seen<'_, 'a>,
        of: usize,
        path: impl FnOnce() -> String,
    ) -> Visited<'a> {
        let (entered, stopped) = (self.visit)(seen.clone());
        if !matches!(stopped, Some(Stopped::Going)) {
            return (entered, stopped);
        }
        self.going.push_back(Going {
            above: Rc::clone(seen.above),
            name: seen.name.to_owned(),
            path: path(),
            place: seen.place,
            within: seen.within,
            may_hold: seen.may_hold,
            root: seen.root,
            top: seen.top,
            of,
        });
        (entered, None)
    }

    /// Visits again what programs were deleting, for as long as they go on with it: until all of it is done or
    /// none of it was for [`ANSWER_WAIT`]. What is gone then is done with, what is there is visited like any
    /// other, with all below it, and only what was being deleted at each of these visits counts as left. The
    /// limit of the pass ends this, too. This helper must hold neither the turn nor the place of a file. Inputs:
    /// all roots and what is left in each.
    fn again(&mut self, roots: &[Root<'a>], left: &mut [Left]) {
        let mut met = vec![true; roots.len()];
        let mut stay = VecDeque::new();
        if !self.going.is_empty() {
            held_up("deleting");
        }
        let (mut began, mut went) = (Instant::now(), false);
        loop {
            let Some(going) = self.going.pop_front() else {
                if !went {
                    break;
                }
                std::mem::swap(&mut self.going, &mut stay);
                if !self.going.is_empty() {
                    held_up("went");
                }
                (began, went) = (Instant::now(), false);
                continue;
            };
            let (entered, stopped) = loop {
                let done = (self.visit)(going.seen());
                let waits_on = matches!(done.1, Some(Stopped::Going));
                if !waits_on || began.elapsed() >= ANSWER_WAIT {
                    break done;
                }
                std::thread::sleep(BETWEEN);
                waits(BETWEEN);
            };
            if matches!(stopped, Some(Stopped::Going)) {
                stay.push_back(going);
                continue;
            }
            went = true;
            let here = if going.of == 0 {
                0..roots.len()
            } else {
                going.of..going.of + 1
            };
            let ends = match stopped {
                Some(Stopped::Busy) => Some(Ends::Busy),
                Some(Stopped::Endless) => Some(Ends::Endless),
                stopped => {
                    if let Some(stopped) = stopped {
                        left[going.of + going.place.root].add(stopped, || going.path.clone());
                    }
                    let folder = entered.map(|entered| Inside::of(&going.name, entered));
                    self.below(
                        folder,
                        (&going.path, &going.above),
                        (&roots[here.clone()], going.of),
                        &mut left[here.clone()],
                        &mut met[here],
                    )
                }
            };
            if let Some(ends) = ends {
                left.iter_mut()
                    .zip(ends.each(roots))
                    .for_each(|(left, ended)| *left = ended);
                self.going.clear();
                stay.clear();
            }
        }
        for going in stay {
            left[going.of + going.place.root].add(Stopped::Going, || going.path.clone());
        }
    }
}

/// What ends a walk before its time.
#[derive(Clone, Copy)]
enum Ends {
    Busy,
    Endless,
}

impl Ends {
    /// What a walk gives that ended so: each root has something left. Input: its roots.
    fn each(self, roots: &[Root<'_>]) -> Vec<Left> {
        let left = roots.iter().map(|root| Left {
            count: 1,
            first: Some((
                root.path.to_owned(),
                match self {
                    Self::Busy => Stopped::Busy,
                    Self::Endless => Stopped::Endless,
                },
            )),
            later: None,
            guarded: 0,
        });
        left.collect()
    }
}

/// Takes note of the last folder a walk is in when it held more than each one before. Inputs: the folder
/// that held the most, the path the walk began at and the folders it is in.
fn fuller(most: &mut (String, u64), top: &str, way: &[Inside<'_>]) {
    let entries = way.last().expect("the walk is in a folder").entries;
    if entries > most.1 {
        *most = (path_to(top, way, None), entries);
    }
}

/// The path of an entry, or of the last folder a walk is in. Inputs: the path the walk began at, the
/// folders it is in and the entry, if any.
fn path_to(top: &str, way: &[Inside<'_>], name: Option<&OsStr>) -> String {
    let folders = way.iter().skip(1).map(|folder| folder.name.as_os_str());
    let mut place = top.to_owned();
    for part in folders.chain(name) {
        place.push('\\');
        place.push_str(&part.to_string_lossy());
    }
    place
}

/// The most links one path may lead through, as many as Windows follows.
const LINKS_MAX: u32 = 63;

/// The folders held on a way that was gone, each by the path it was reached by, from the top of a volume on.
type Way = Vec<(String, File)>;

/// Which links a way goes through: none in the project, whoever made it, where one is told, and none below a
/// folder the agent wrote in, where it counts as nothing; and how many it went through yet.
struct Links<'a> {
    project: Option<&'a str>,
    wrote: Option<&'a str>,
    followed: u32,
}

/// Opens the folder a path is in, from the top of its drive on by one name after another in the folder held
/// before, so none of them is exchanged meanwhile. A link or junction on the way is followed, as the owner's
/// own ones are to be, a mounted drive or a folder kept elsewhere, unless an agent may have put it there
/// ([`open_to_agents`]), or below a folder the agent wrote in, where it counts as nothing. What it leads to is
/// gone to in the same way, with the same held for each link there. No link in the project is followed, nor the
/// project's folder when it is one: an agent that ended may have left it. A folder whose
/// list this account may not read is gone through, and a link whose list it may not read is not followed.
/// Inputs: the path, the folder the agent wrote in, if any is around it, and the project's folder where that
/// counts. Output: the folder and the last name of the path, none when the folder is gone, or why it cannot be
/// told.
pub(super) fn above<'p>(
    path: &'p str,
    wrote: Option<&str>,
    project: Option<&str>,
) -> Result<Option<(File, &'p OsStr)>, Stopped> {
    let (folder, name) = path.rsplit_once('\\').expect("a path has a folder");
    if away(folder) {
        return Err(Stopped::Away);
    }
    let mut names = folder.split('\\');
    let drive = names.next().expect("a path has a drive");
    let way = vec![(drive.to_owned(), top(drive)?)];
    let names = names.map(OsString::from).collect();
    let mut links = Links {
        project,
        wrote,
        followed: 0,
    };
    let way = gone_to(way, names, &mut links)?;
    Ok(way.map(|way| (last(way), OsStr::new(name))))
}

/// Opens the top of a volume, to read its list where this account may. Input: its path without the last
/// backslash. Output: the handle, or the error.
fn top(volume: &str) -> io::Result<File> {
    let opened = |access: u32| {
        OpenOptions::new()
            .access_mode(access)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(format!("{volume}\\"))
    };
    match opened(LOOKS) {
        Err(error) if denied(&error) => opened(FILE_READ_ATTRIBUTES),
        opened => opened,
    }
}

fn last(mut way: Way) -> File {
    way.pop().expect("a way begins at the top of a volume").1
}

/// Goes on from a held folder by names, as [`above`] says. Inputs: the way to that folder, the names, of which
/// `..` goes back, and the links it may go through. Output: the way to the last name, none when a folder is gone,
/// or why it cannot be told.
fn gone_to(
    mut way: Way,
    names: Vec<OsString>,
    links: &mut Links<'_>,
) -> Result<Option<Way>, Stopped> {
    let at = |way: &Way| {
        way.last()
            .expect("a way begins at the top of a volume")
            .0
            .clone()
    };
    let mut so_far = at(&way);
    for name in names {
        if name == ".." {
            if way.len() == 1 {
                return Ok(None);
            }
            way.pop();
            so_far = at(&way);
            continue;
        }
        let (_, held) = way.last().expect("a way begins at the top of a volume");
        let Some(next) = stepped(held, &name, Opens::ItselfLocked)? else {
            return Ok(None);
        };
        let below = links.wrote.is_some_and(|wrote| within(&so_far, wrote));
        so_far = format!("{so_far}\\{}", name.to_string_lossy());
        let tag: FILE_ATTRIBUTE_TAG_INFO = info(&next, FileAttributeTagInfo)?;
        if !leads_elsewhere(tag.FileAttributes, tag.ReparseTag) {
            if tag.FileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
                return Ok(None);
            }
            way.push((so_far.clone(), next));
            continue;
        }
        if below {
            return Ok(None);
        }
        let in_project = links
            .project
            .is_some_and(|project| within(&so_far, project));
        if in_project || [held, &next].into_iter().any(agents_may_change) {
            return Err(Stopped::Linked(so_far));
        }
        links.followed += 1;
        if links.followed > LINKS_MAX {
            let code = ERROR_CANT_RESOLVE_FILENAME.cast_signed();
            return Err(Stopped::Windows(io::Error::from_raw_os_error(code)));
        }
        let held = held.try_clone()?;
        let Some(led) = led_to(way, &next, &so_far, links)? else {
            return Ok(None);
        };
        let Some(theirs) = stepped(&held, &name, Opens::WhereItLeads)? else {
            return Ok(None);
        };
        let (_, reached) = led.last().expect("a way begins at the top of a volume");
        if !same(reached, &theirs)? {
            return Err(Stopped::Moved);
        }
        way = led;
    }
    Ok(Some(way))
}

/// Goes where a held link leads ([`gone_to`]). Inputs: the way to the folder it is in, the link and its path and
/// the links it may go through. Output: the way from which the next name goes on, none when nothing is there, or
/// why it cannot be told, as for a link that is none Windows follows by names.
fn led_to(
    mut way: Way,
    link: &File,
    path: &str,
    links: &mut Links<'_>,
) -> Result<Option<Way>, Stopped> {
    let named = |names: Vec<Vec<u16>>| -> Vec<OsString> {
        names.iter().map(|name| OsString::from_wide(name)).collect()
    };
    match leads(&reparse_data(&to_ask(link)?)?) {
        None => Err(Stopped::Linked(path.to_owned())),
        Some(Leads::Beside { from_top, names }) => {
            if from_top {
                way.truncate(1);
            }
            gone_to(way, named(names), links)
        }
        Some(Leads::Whole {
            top: volume,
            names,
            junction,
        }) => {
            let begins = match top(&volume) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                opened => opened?,
            };
            let led = gone_to(vec![(volume, begins)], named(names), links)?;
            Ok(led.map(|led| {
                if !junction {
                    return led;
                }
                way.push((path.to_owned(), last(led)));
                way
            }))
        }
    }
}

/// Opens a held link once more as itself, to ask what it holds.
fn to_ask(link: &File) -> io::Result<File> {
    let call = Call {
        access: FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        share: SHARE_ALL,
        disposition: FILE_OPEN,
        options: FILE_OPEN_NO_RECALL | FILE_SYNCHRONOUS_IO_NONALERT,
    };
    nt_create(link, &[], &call, None)
}

/// Opens one folder on the way of [`above`], to read its list where this account may. Inputs: the folder it is
/// in, its name and whether a link is followed. Output: the handle, none when nothing is there, or the error.
fn stepped(above: &File, name: &OsStr, opens: Opens) -> Result<Option<File>, Stopped> {
    match entry(above, name, LOOKS, opens) {
        Err(Stopped::Windows(error)) if denied(&error) => {
            entry(above, name, FILE_READ_ATTRIBUTES, opens)
        }
        opened => opened,
    }
}

fn agents_may_change(held: &File) -> bool {
    list::read(held).map_or(true, |found| open_to_agents(found.list.as_deref()))
}

fn denied(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied
}

impl Left {
    /// Counts one failure and names the first, and the first that passes. Inputs: the failure and the path it is at.
    fn add(&mut self, stopped: Stopped, path: impl Fn() -> String) {
        self.count += 1;
        if self.later.is_none() && stopped.passes() {
            self.later = Some(path());
        }
        self.guarded += usize::from(matches!(stopped, Stopped::Guarded));
        if self.first.is_none() {
            self.first = Some((path(), stopped));
        }
    }
}

/// Whether an open file or folder is deleted for good: its name leads to nothing, or to something else. One
/// that a program is deleting is not, since that program may take it back. Inputs: the folder it is in, its
/// name there and itself.
pub(super) fn gone(above: &File, name: &OsStr, held: &File) -> bool {
    in_deletion(held) && replaced(held, &opened(above, name))
}

/// What a visit that failed tells of something that was deleted meanwhile: nothing when it is [`gone`], and that
/// a program is deleting it when that one may still take it back. Inputs: the folder it is in, its name there,
/// itself and the failure, if any. Output: the failure that counts, if any.
pub(super) fn unless_gone(
    above: &File,
    name: &OsStr,
    held: &File,
    stopped: Option<Stopped>,
) -> Option<Stopped> {
    let stopped = stopped?;
    if !in_deletion(held) {
        return Some(stopped);
    }
    match opened(above, name) {
        now if replaced(held, &now) => None,
        Err(Stopped::Going) if !matches!(stopped, Stopped::Busy | Stopped::Endless) => {
            Some(Stopped::Going)
        }
        _ => Some(stopped),
    }
}

fn replaced(held: &File, now: &Result<Option<(File, bool)>, Stopped>) -> bool {
    match now {
        Ok(None) => true,
        Ok(Some((now, _))) => same(held, now).is_ok_and(|same| !same),
        Err(_) => false,
    }
}

/// Whether an open file or folder is deleted or a program is deleting it. A folder that is holds nothing:
/// Windows deletes none that does, and lets nothing be made in it.
fn in_deletion(held: &File) -> bool {
    info::<FILE_STANDARD_INFO>(held, FileStandardInfo)
        .is_ok_and(|found| found.DeletePending || found.NumberOfLinks == 0)
}

/// Opens one entry of a held folder as itself, to read or change its access list alone. What another program
/// keeps a lock on is opened, too: such a lock is on the content, which the handle does not reach. Inputs: the
/// folder, the name, the access, to the list and the attributes only, and whether a link is followed. Output: the
/// handle, none when nothing is there or the folder itself is deleted, for which Windows answers as for an entry
/// that is being deleted, or why it cannot be looked at, as one that is.
pub(super) fn entry(
    above: &File,
    name: &OsStr,
    access: u32,
    opens: Opens,
) -> Result<Option<File>, Stopped> {
    assert!(opens != Opens::Itself, "no lock is waited for");
    assert!(access & !(LOOKS | WRITE_DAC) == 0, "no content is reached");
    let call = Call {
        access,
        share: SHARE_ALL,
        disposition: FILE_OPEN,
        options: FILE_OPEN_NO_RECALL,
    };
    match nt_tried(above, &segment(name)?, &call, None, opens) {
        Err(STATUS_DELETE_PENDING) if in_deletion(above) => Ok(None),
        Err(STATUS_DELETE_PENDING) => Err(Stopped::Going),
        asked => Ok(there(asked)?),
    }
}

/// Opens one entry of a held folder as itself to read its list, and to change it where this account
/// may, also while another program keeps a lock on it ([`entry`]). Inputs: the folder and the name.
/// Output: the handle and whether the list may be changed through it, none for an entry that is gone, or
/// why it cannot be looked at.
pub(super) fn opened(above: &File, name: &OsStr) -> Result<Option<(File, bool)>, Stopped> {
    match entry(above, name, LOOKS | WRITE_DAC, Opens::ItselfLocked) {
        Err(Stopped::Windows(error)) if denied(&error) => {}
        opened => return Ok(opened?.map(|held| (held, true))),
    }
    match entry(above, name, LOOKS, Opens::ItselfLocked) {
        Err(Stopped::Windows(error)) if denied(&error) => Err(Stopped::Unread(error)),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::bounded::waits;
    use std::cell::{Cell, RefCell};
    use std::fs;
    use std::io::Write;
    use std::path::Path;
    use std::time::Duration;
    use windows_sys::Win32::Foundation::ERROR_DISK_FULL;

    const LONG: Duration = Duration::from_secs(1);

    /// Walks a folder while whoever is in it puts another one into each folder the walk comes to, so there
    /// is always one more below. Inputs: the folder, the limit and how long each visit waits. Output: how
    /// many were visited, and what is left.
    fn chased(top: &Path, limit: &mut Limit, wait: Duration) -> (usize, Vec<Left>) {
        let path = top.to_str().unwrap();
        let roots = [Root { path, wrote: true }];
        let visits = Cell::new(0);
        let mut deepest = top.to_path_buf();
        let left = walked(&roots, limit, &mut |seen| {
            visits.set(visits.get() + 1);
            waits(wait);
            deepest.push("n");
            fs::create_dir(&deepest).unwrap();
            let (held, _) = opened(seen.above, seen.name).unwrap().unwrap();
            let folder = to_list(&held, 0).unwrap();
            (Some((folder, seen.place)), None)
        });
        (visits.get(), left)
    }

    #[test]
    fn a_walk_an_agent_keeps_feeding_ends_at_its_limit() {
        const VISITS: usize = 300;
        for (limit, wait, visits) in [
            (Limit::of(VISITS as u64, LONG), Duration::ZERO, VISITS),
            (Limit::of(u64::MAX, LONG), LONG / 10, 10),
        ] {
            let top = tempfile::tempdir().unwrap();
            let mut limit = limit;
            let (visited, left) = chased(top.path(), &mut limit, wait);
            assert_eq!(visited, visits);
            let (path, why) = left[0].first.as_ref().unwrap();
            assert_eq!(path, top.path().to_str().unwrap());
            assert!(matches!(why, Stopped::Endless), "{why}");
            let (visited, left) = chased(top.path(), &mut limit, Duration::ZERO);
            assert_eq!(
                (visited, left[0].count),
                (0, 1),
                "the next walk of the pass"
            );
        }
    }

    /// The pass ends in the second of three folders, which it came to more files of than of the first.
    #[test]
    fn a_pass_that_ends_names_the_folder_that_held_the_most() {
        let top = tempfile::tempdir().unwrap();
        for (name, files) in [("a", 20), ("b", 90), ("c", 3)] {
            let folder = top.path().join(name);
            fs::create_dir(&folder).unwrap();
            for file in 0..files {
                fs::write(folder.join(file.to_string()), "").unwrap();
            }
        }
        let path = top.path().to_str().unwrap();
        let roots = [Root { path, wrote: true }];
        let mut limit = Limit::of(70, LONG);
        let left = walked(&roots, &mut limit, &mut |seen| {
            let (held, _) = opened(seen.above, seen.name).unwrap().unwrap();
            let folder = seen.may_hold.then(|| to_list(&held, 0).unwrap());
            (folder.map(|folder| (folder, seen.place)), None)
        });
        assert!(matches!(left[0].first, Some((_, Stopped::Endless))));
        let reached = limit.reached();
        assert_eq!((reached.entries, reached.waited), (70, None));
        let (fullest, entries) = reached.most.unwrap();
        assert_eq!(fullest, format!(r"{path}\b"));
        assert!((20..=70).contains(&entries), "{entries}");
    }

    /// A thousand files that a program is deleting hold a walk up for one wait in each round at its end, not for
    /// one each. A round looks once at each of them, and at the first that stays again every [`BETWEEN`] for as
    /// long as the wait. Another round comes only when something went in the last one, here a folder that is there
    /// again and is gone through once; the files that stay count as left.
    #[test]
    fn what_is_being_deleted_is_waited_for_once_in_each_round() {
        const FILES: usize = 1_000;
        const WAITS: usize = (ANSWER_WAIT.as_millis() / BETWEEN.as_millis()) as usize;
        let top = tempfile::tempdir().unwrap();
        for file in 0..FILES {
            fs::write(top.path().join(file.to_string()), "").unwrap();
        }
        let back = top.path().join("back");
        fs::create_dir(&back).unwrap();
        fs::write(back.join("below"), "").unwrap();
        let path = top.path().to_str().unwrap();
        let roots = [Root { path, wrote: true }];
        for (stays, rounds, waits) in [(false, 1, 0), (true, 2, WAITS)] {
            let began = Instant::now();
            let came = RefCell::new(Vec::new());
            let left = walked(&roots, &mut Limit::default(), &mut |seen| {
                let first = !came.borrow().contains(&seen.name.to_owned());
                came.borrow_mut().push(seen.name.to_owned());
                if !seen.may_hold && seen.name != "below" && (first || stays) {
                    return (None, Some(Stopped::Going));
                }
                if seen.name == "back" && first {
                    return (None, Some(Stopped::Going));
                }
                let (held, _) = opened(seen.above, seen.name).unwrap().unwrap();
                let folder = seen.may_hold.then(|| to_list(&held, 0).unwrap());
                (folder.map(|folder| (folder, seen.place)), None)
            });
            let took = began.elapsed();
            let said = format!("{FILES} files in deletion, stay {stays}: {took:?}");
            let came = came.into_inner();
            writeln!(io::stderr(), "{said}, {} looks", came.len()).unwrap();
            let wanted = if stays { FILES } else { 0 };
            let later = left[0].later.is_some();
            assert_eq!((left[0].count, later), (wanted, stays));
            let looks = |name: &str| came.iter().filter(|one| *one == name).count();
            assert_eq!((looks("back"), looks("below")), (2, 1));
            let once_a_round = 1 + rounds;
            let files = (0..FILES).map(|file| looks(&file.to_string()));
            let more: Vec<usize> = files.filter(|looks| *looks != once_a_round).collect();
            let bound = once_a_round + rounds * waits;
            assert!(
                more.len() <= 1
                    && more
                        .iter()
                        .all(|looks| (once_a_round..=bound).contains(looks)),
                "{more:?} looks at a file, not {once_a_round} or, at one, up to {bound}"
            );
            let least = if stays {
                ANSWER_WAIT * 2
            } else {
                Duration::ZERO
            };
            assert!(took >= least, "each round waits: {took:?}");
            assert!(took < ANSWER_WAIT * 20, "one wait, not {FILES}: {took:?}");
        }
    }

    /// Files that go one after the other, the first of the list last, are waited for as long as they go on, also
    /// when that is far longer than one wait. Only the ones that stay count as left.
    #[test]
    fn what_goes_on_being_deleted_is_waited_for() {
        const FILES: u32 = 30;
        const STAY: usize = 3;
        let each = ANSWER_WAIT / 10;
        let top = tempfile::tempdir().unwrap();
        for file in 0..FILES {
            fs::write(top.path().join(format!("{file:02}")), "").unwrap();
        }
        for file in 0..STAY {
            fs::write(top.path().join(format!("stays-{file}")), "").unwrap();
        }
        let path = top.path().to_str().unwrap();
        let roots = [Root { path, wrote: true }];
        let began = Instant::now();
        let left = walked(&roots, &mut Limit::default(), &mut |seen| {
            if seen.top {
                let (held, _) = opened(seen.above, seen.name).unwrap().unwrap();
                return (Some((to_list(&held, 0).unwrap(), seen.place)), None);
            }
            let file = seen.name.to_str().unwrap().parse::<u32>();
            let gone = file.is_ok_and(|file| began.elapsed() >= each * (FILES - file));
            (None, (!gone).then_some(Stopped::Going))
        });
        let took = began.elapsed();
        assert!(took >= each * FILES, "{took:?}");
        assert_eq!((left[0].count, left[0].later.is_some()), (STAY, true));
        let (first, _) = left[0].first.as_ref().unwrap();
        assert!(first.contains("stays-"), "{first}");
        assert_eq!(left[0].later.as_ref(), Some(first));
    }

    /// What another program or the moment keeps from a walk is done by a later one; what this account may not do,
    /// or nobody can read, is not.
    #[test]
    fn what_a_later_walk_may_do_is_told_from_what_stays() {
        const CHANGE: &str = "change its access list";
        let failed = |code: u32| io::Error::from_raw_os_error(code.cast_signed());
        let list = |code: u32| Stopped::List(Fault::Windows { step: CHANGE, code });
        for (stopped, later) in [
            (Stopped::Going, true),
            (Stopped::List(Fault::ChangedMeanwhile), true),
            (list(ERROR_SHARING_VIOLATION), true),
            (list(ERROR_DISK_FULL), true),
            (failed(ERROR_SHARING_VIOLATION).into(), true),
            (list(ERROR_ACCESS_DENIED), false),
            (Stopped::List(Fault::Unreadable("it is too long")), false),
            (failed(ERROR_ACCESS_DENIED).into(), false),
            (Stopped::Unread(failed(ERROR_ACCESS_DENIED)), false),
            (Stopped::Fixed, false),
        ] {
            assert_eq!(stopped.passes(), later, "{stopped:?}");
            let mut left = Left::default();
            left.add(Stopped::Fixed, || "first".to_owned());
            left.add(stopped, || "second".to_owned());
            assert_eq!(left.count, 2);
            assert!(matches!(&left.first, Some((path, _)) if path == "first"));
            assert_eq!(left.later.as_deref(), later.then_some("second"));
        }
    }

    /// The names a listing gave before its folder was removed lead to nothing, though Windows says that they are
    /// being deleted.
    #[test]
    fn what_was_in_a_folder_that_was_removed_is_gone() {
        let top = tempfile::tempdir().unwrap();
        let folder = top.path().join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("file.txt"), "x").unwrap();
        let (around, _) = above(folder.join("file.txt").to_str().unwrap(), None, None)
            .unwrap()
            .unwrap();
        let held = to_list(&around, 0).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        for held in [&around, &held] {
            assert!(in_deletion(held));
            assert!(matches!(opened(held, OsStr::new("file.txt")), Ok(None)));
        }
    }
}
