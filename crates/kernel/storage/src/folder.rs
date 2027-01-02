use std::collections::BTreeMap;
use std::io::{self, ErrorKind};
use std::ops::ControlFlow;

use serde::{Deserialize, Serialize};

mod paths;
#[cfg(test)]
mod tests;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(all(test, windows))]
pub(crate) mod windows_tests;

#[cfg(unix)]
pub use unix::{Below, about, flush, linked, look, plain, told};
#[cfg(windows)]
pub use windows::{Below, about, flush, linked, look, plain, told};

pub use paths::{holds, moved, path_of};

/// What tells a file or link as it stood from any other of its disk and from itself after a
/// write. The number of its device is no part of it, since that is another one once the disk is
/// attached again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Mark {
    number: u64,
    size: u64,
    written: (i64, i64),
}

impl Mark {
    /// The bytes it held.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Whether both are one file, written to since or not.
    pub fn one_file(&self, other: &Self) -> bool {
        self.number == other.number
    }
}

/// What the disk says of an open file that tells it from another program's of its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Told {
    /// The number the disk tells the file by.
    pub number: u64,
    /// How many names the file has.
    pub names: u64,
    /// Whether only its owner has rights to it in the way [`Below::create_private`] gives them,
    /// which no other program gives a file by itself.
    pub private: bool,
}

/// What an entry of a folder is, a link as itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Folder,
    File,
    /// A link, which on Windows every reparse point is, or a pipe, a socket or a device.
    Other,
}

/// What the disk says of an entry, a link as itself. Times are in seconds and nanoseconds since
/// 1970.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct About {
    pub kind: Kind,
    /// The number of its disk, another one once the disk is attached again.
    pub disk: u64,
    /// The number the disk tells it by.
    pub number: u64,
    /// The bytes of a file.
    pub size: u64,
    /// When its content was last written.
    pub written: (i64, i64),
    /// When that or anything else of it, its name or its rights, last changed.
    pub changed: (i64, i64),
    /// Its kind and mode on macOS and Linux, its attributes on Windows.
    pub rights: u32,
    /// How many names it has.
    pub names: u64,
    /// Whether it is this account's. Windows tells that of an open file only, and none of an entry
    /// that is looked at by its name. What the administrators or Windows itself own counts as this
    /// account's there.
    pub own: Option<bool>,
}

impl About {
    /// Whether it is a plain file with one name that is not known to be another account's. Of an
    /// open file that says that it is this account's.
    pub fn is_own_file(&self) -> bool {
        self.kind == Kind::File && self.names == 1 && self.own != Some(false)
    }

    /// Whether it is a link that stands for a folder, which on Windows a junction, a mounted disk and
    /// every other reparse point on a folder is. Always no on macOS and Linux, where no program takes a
    /// link for a folder unless it means to.
    pub fn is_linked_folder(&self) -> bool {
        #[cfg(windows)]
        let is_folder = self.rights & windows::IS_FOLDER != 0;
        #[cfg(not(windows))]
        let is_folder = false;
        is_folder && self.kind == Kind::Other
    }
}

/// Whether an error says that another program keeps a file, a folder or a part of a file to itself,
/// so that a later try may do. Only Windows says so. Input: an error of a step of this module or of a
/// read of a file it opened.
pub fn is_held(error: &io::Error) -> bool {
    #[cfg(windows)]
    let by_code = matches!(
        error.raw_os_error(),
        Some(windows::SHARED | windows::LOCKED)
    );
    #[cfg(not(windows))]
    let by_code = false;
    by_code || Stopped::of(error).is_some_and(Stopped::is_open)
}

/// Why a step on something the disk holds was not taken, with the path it is at. It rides inside
/// an [`io::Error`] and only Windows gives it; [`Stopped::of`] finds it there.
#[derive(Debug, PartialEq, Eq)]
pub struct Stopped {
    path: Vec<u8>,
    /// Whether another program is known to have it open, and not only one of the two reasons.
    open: bool,
}

impl Stopped {
    /// The one an error holds, none for any other error.
    pub fn of(error: &io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }

    /// The path the step stopped at, below the folder it was asked of.
    pub fn path(&self) -> &[u8] {
        &self.path
    }

    /// Whether another program is known to have it open. Otherwise that, or missing rights.
    pub fn is_open(&self) -> bool {
        self.open
    }
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = String::from_utf8_lossy(&self.path);
        if self.open {
            write!(f, "{path} is open in another program")
        } else {
            write!(
                f,
                "{path} can't be changed, or something in it is open in another program"
            )
        }
    }
}

impl std::error::Error for Stopped {}

/// What stands at a path: a folder with its mode, or anything else with its mark. Windows has no
/// modes, so every folder there has one that lets its owner do everything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stood {
    Nothing,
    Folder(u32),
    Thing(Mark),
}

/// What a disk can do in one step.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Rename a file and refuse to replace another.
    RenameNew,
    /// Give a file a second name.
    Link,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static LACKS: std::cell::Cell<&'static [Step]> = const { std::cell::Cell::new(&[]) };
}

/// Has this thread's disk lack steps while `run` runs. Inputs: the steps and what runs.
#[cfg(any(test, feature = "test-support"))]
pub fn lacking<T>(steps: &'static [Step], run: impl FnOnce() -> T) -> T {
    LACKS.set(steps);
    let done = run();
    LACKS.set(&[]);
    done
}

/// Whether the disk is told to lack a step.
#[cfg(any(test, feature = "test-support"))]
fn lacks(step: Step) -> bool {
    LACKS.get().contains(&step)
}

/// Whether the disk is told to lack a step.
#[cfg(not(any(test, feature = "test-support")))]
fn lacks(_: Step) -> bool {
    false
}

#[cfg(any(test, feature = "test-support"))]
type Seen = fn(&'static str);

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static SEEN: std::cell::Cell<Option<Seen>> = const { std::cell::Cell::new(None) };
}

/// Tells of each call this thread makes of the disk while `run` runs. Inputs: what is told the
/// kind of each call, and what runs.
#[cfg(any(test, feature = "test-support"))]
pub fn seeing<T>(seen: Seen, run: impl FnOnce() -> T) -> T {
    struct Over(Option<Seen>);
    impl Drop for Over {
        fn drop(&mut self) {
            SEEN.set(self.0);
        }
    }
    let _over = Over(SEEN.replace(Some(seen)));
    run()
}

/// Tells of one call of the disk. Input: its kind.
#[cfg(all(unix, any(test, feature = "test-support")))]
fn did(what: &'static str) {
    if let Some(seen) = SEEN.get() {
        seen(what);
    }
}

/// Tells of one call of the disk. Input: its kind.
#[cfg(all(unix, not(any(test, feature = "test-support"))))]
fn did(_: &'static str) {}

/// The most folders one walk holds open, one in the other.
const DEEPEST: usize = 64;

/// The names in a folder, each with what it is.
pub type Listing = Vec<(Vec<u8>, Kind)>;

impl Below {
    /// Goes through this folder and those below it, each opened from the one it is in, so that
    /// depth costs once. `look` is told each folder by its path with its listing, each name with
    /// whether it is a folder, or why it has none, and names the folders to go into. Inputs: the
    /// entries that may still be listed, whether the time is over, and `look`. Output: whether all
    /// was listed, or what `look` ended with.
    pub fn walk<T>(
        &self,
        left: &mut usize,
        over: &dyn Fn() -> bool,
        mut look: impl FnMut(&[u8], io::Result<&[(Vec<u8>, bool)]>) -> ControlFlow<T, Vec<Vec<u8>>>,
    ) -> ControlFlow<T, bool> {
        let (mut all, mut path) = (true, Vec::new());
        let mut levels: Vec<(Self, Vec<Vec<u8>>, usize)> = Vec::new();
        let mut next = self.down(b"");
        loop {
            let found = next.and_then(|folder| {
                let Some(folder) = folder else {
                    return Ok(None);
                };
                if over() {
                    return Ok(Some(None));
                }
                let (listing, whole) = folder.listing(*left, over)?;
                Ok(Some(Some((folder, listing, whole))))
            });
            match found {
                Ok(None) => {}
                Ok(Some(None)) => return ControlFlow::Continue(false),
                Ok(Some(Some((folder, listing, whole)))) => {
                    *left = left.saturating_sub(listing.len());
                    let listing: Vec<_> = listing
                        .into_iter()
                        .map(|(name, kind)| (name, kind == Kind::Folder))
                        .collect();
                    let into = look(&path, Ok(&listing))?;
                    if !whole {
                        return ControlFlow::Continue(false);
                    }
                    levels.push((folder, into, path.len()));
                }
                Err(error) => {
                    look(&path, Err(error))?;
                }
            }
            next = loop {
                let depth = levels.len();
                let Some((folder, names, length)) = levels.last_mut() else {
                    return ControlFlow::Continue(all);
                };
                path.truncate(*length);
                let Some(name) = names.pop() else {
                    levels.pop();
                    continue;
                };
                if depth == DEEPEST {
                    all = false;
                    continue;
                }
                if !path.is_empty() {
                    path.push(b'/');
                }
                path.extend_from_slice(&name);
                break folder.down(&name);
            };
        }
    }

    /// The first entries of this folder as [`Self::entries_up_to`] gives them, listed until the time is
    /// over. Inputs: how many are given at most and whether the time is over. Output: them, and whether
    /// they are all of them.
    ///
    /// # Errors
    ///
    /// As [`Self::entries_up_to`].
    pub fn entries_until(
        &self,
        most: usize,
        over: &dyn Fn() -> bool,
    ) -> io::Result<(Listing, bool)> {
        self.listing(most, over)
    }

    /// The first entries of this folder by their names, each with what it is. Input: how many are
    /// given at most. A name that is not text keeps bytes on Windows that every other call refuses.
    ///
    /// # Errors
    ///
    /// The disk's own.
    pub fn entries_up_to(&self, most: usize) -> io::Result<Vec<(Vec<u8>, Kind)>> {
        Ok(self.listing(most, &|| false)?.0)
    }

    /// Every entry of this folder by its name, each with what it is, as [`Self::entries_up_to`]
    /// gives them.
    ///
    /// # Errors
    ///
    /// The disk's own.
    pub fn entries(&self) -> io::Result<Vec<(Vec<u8>, Kind)>> {
        self.entries_up_to(usize::MAX)
    }
}

/// The one name a step right in a held folder takes, or the error for anything else.
fn one(name: &[u8]) -> io::Result<&[u8]> {
    match split(name)? {
        (b"", name) => Ok(name),
        _ => Err(ErrorKind::InvalidInput.into()),
    }
}

/// A path as the parts before its last one, and the last one, or an error for a path that
/// could name anything but an entry below.
fn split(path: &[u8]) -> io::Result<(&[u8], &[u8])> {
    let plain = |part: &[u8]| !matches!(part, b"" | b"." | b"..") && !part.contains(&0);
    if !path.split(|byte| *byte == b'/').all(plain) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let at = path.iter().rposition(|byte| *byte == b'/');
    Ok(at.map_or((b"".as_slice(), path), |at| (&path[..at], &path[at + 1..])))
}

/// Every folder a path is in, the outermost first.
pub fn folders_of(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    let ends = path.iter().enumerate().filter(|(_, byte)| **byte == b'/');
    ends.map(|(end, _)| &path[..end])
}

/// A path with its last part replaced.
pub fn beside(path: &[u8], leaf: &[u8]) -> Vec<u8> {
    let at = path.iter().rposition(|byte| *byte == b'/');
    [at.map_or(b"".as_slice(), |at| &path[..=at]), leaf].concat()
}

/// The names folders hold, each folder read once.
#[derive(Default)]
pub struct Names(BTreeMap<Vec<u8>, Vec<(Vec<u8>, u64)>>);

impl Names {
    /// The name the disk has for what stands at a path, which can differ from the path's in
    /// letter case or accent form. Inputs: the folder and the path. Output: the name.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] when nothing stands there, or the disk's own.
    pub fn real(&mut self, below: &Below, path: &[u8]) -> io::Result<Vec<u8>> {
        let (parent, leaf) = split(path)?;
        if !self.0.contains_key(parent) {
            self.0.insert(parent.to_vec(), below.names(parent)?);
        }
        let held = &self.0[parent];
        if held.iter().any(|(name, _)| name == leaf) {
            return Ok(leaf.to_vec());
        }
        let number = below.number(path)?;
        let same = held.iter().find(|(_, held)| *held == number);
        Ok(same.map_or_else(|| leaf.to_vec(), |(name, _)| name.clone()))
    }
}
