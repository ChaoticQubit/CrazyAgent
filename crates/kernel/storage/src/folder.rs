#[cfg(unix)]
use std::collections::BTreeMap;
#[cfg(unix)]
use std::io::{self, ErrorKind};

use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;
#[cfg(unix)]
mod unix;

#[cfg(unix)]
pub use unix::Below;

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

/// What stands at a path: a folder with its mode, or anything else with its mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stood {
    Nothing,
    Folder(u32),
    Thing(Mark),
}

/// What a disk can do in one step.
#[cfg(unix)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Rename a file and refuse to replace another.
    RenameNew,
    /// Give a file a second name.
    Link,
}

#[cfg(all(unix, any(test, feature = "test-support")))]
thread_local! {
    static LACKS: std::cell::Cell<&'static [Step]> = const { std::cell::Cell::new(&[]) };
}

/// Has this thread's disk lack steps while `run` runs. Inputs: the steps and what runs.
#[cfg(all(unix, any(test, feature = "test-support")))]
pub fn lacking<T>(steps: &'static [Step], run: impl FnOnce() -> T) -> T {
    LACKS.set(steps);
    let done = run();
    LACKS.set(&[]);
    done
}

/// Whether the disk is told to lack a step.
#[cfg(all(unix, any(test, feature = "test-support")))]
fn lacks(step: Step) -> bool {
    LACKS.get().contains(&step)
}

/// Whether the disk is told to lack a step.
#[cfg(all(unix, not(any(test, feature = "test-support"))))]
fn lacks(_: Step) -> bool {
    false
}

/// A path as the parts before its last one, and the last one, or an error for a path that
/// could name anything but an entry below.
#[cfg(unix)]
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
#[cfg(unix)]
#[derive(Default)]
pub struct Names(BTreeMap<Vec<u8>, Vec<(Vec<u8>, u64)>>);

#[cfg(unix)]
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
