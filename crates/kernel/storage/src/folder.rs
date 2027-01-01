use std::collections::BTreeMap;
use std::io::{self, ErrorKind};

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
pub use unix::{Below, told};
#[cfg(windows)]
pub use windows::{Below, told};

pub use paths::{holds, moved};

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
