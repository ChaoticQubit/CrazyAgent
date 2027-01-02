use std::fs::File;
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::Path;

pub(super) use kernel_storage::folder::Kind;
use kernel_storage::folder::{self, Below};

use super::{TOOK_LONG, UNSAFE, in_time};

/// The most bytes of a file whose text is looked at.
const TEXT_BYTES_MAX: u64 = 64 << 20;

/// The most bytes of an index, a message or a log that is kept.
pub(super) const KEPT_BYTES_MAX: u64 = 256 << 20;

/// The most bytes copied before the time is asked again.
pub(super) const PIECE_BYTES: usize = 1 << 20;

pub(in crate::agents) fn folder(path: &Path) -> Result<Below, &'static str> {
    Below::open(path).map_err(|_| UNSAFE)
}

/// The folder `name` in `at`, or none when nothing is there. A link is a refusal.
pub(in crate::agents) fn inside(
    at: &Below,
    name: impl AsRef<[u8]>,
) -> Result<Option<Below>, &'static str> {
    at.inside(name.as_ref()).map_err(|_| UNSAFE)
}

/// The folder at the end of `parts`, of which there is one at least, below `top`. It must be there.
pub(in crate::agents) fn below(top: &Below, parts: &[&str]) -> Result<Below, &'static str> {
    let (first, rest) = parts.split_first().ok_or(UNSAFE)?;
    let mut at = inside(top, first)?.ok_or(UNSAFE)?;
    for part in rest {
        at = inside(&at, part)?.ok_or(UNSAFE)?;
    }
    Ok(at)
}

/// A new folder `name` in `at`, never one that is there.
pub(in crate::agents) fn made(at: &Below, name: impl AsRef<[u8]>) -> Result<Below, &'static str> {
    at.make_new(name.as_ref()).map_err(|_| UNSAFE)
}

/// Whether anything has a name in a folder, yes where that cannot be told.
pub(in crate::agents) fn exists(at: &Below, name: impl AsRef<[u8]>) -> bool {
    !matches!(at.look(name.as_ref()), Ok(None))
}

/// Every entry of a folder, with what each is.
pub(super) fn entries(at: &Below) -> Result<Vec<(Vec<u8>, Kind)>, &'static str> {
    at.entries().map_err(|_| UNSAFE)
}

/// [`entries`], listed until the time for the work is over, which is then the failure.
pub(super) fn entries_in_time(
    at: &Below,
    over: &dyn Fn() -> bool,
) -> Result<Vec<(Vec<u8>, Kind)>, &'static str> {
    let (found, whole) = at.entries_until(usize::MAX, over).map_err(|_| UNSAFE)?;
    whole.then_some(found).ok_or(TOOK_LONG)
}

/// Whether an entry is a link that git can take for a folder and go into, yes where that cannot be
/// told. Inputs: the folder, the name and what the folder's listing says it is.
pub(super) fn is_linked_folder(at: &Below, name: &[u8], kind: Kind) -> bool {
    cfg!(windows)
        && kind == Kind::Other
        && at.look(name).map_or(true, |found| {
            found.is_some_and(|found| found.is_linked_folder())
        })
}

/// The plain file `name` in `at`, open to read, or none when nothing is there. Anything else
/// is a refusal, and a pipe does not block.
fn plain(at: &Below, name: &[u8]) -> Result<Option<File>, &'static str> {
    at.plain(name).map_err(|_| UNSAFE)
}

/// The bytes of the plain file `name` in `at`, or none when nothing is there.
pub(in crate::agents) fn read(
    at: &Below,
    name: impl AsRef<[u8]>,
) -> Result<Option<Vec<u8>>, &'static str> {
    let Some(file) = plain(at, name.as_ref())? else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.take(TEXT_BYTES_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNSAFE)?;
    (bytes.len() as u64 <= TEXT_BYTES_MAX)
        .then_some(Some(bytes))
        .ok_or(UNSAFE)
}

fn new(at: &Below, name: &[u8]) -> Result<File, &'static str> {
    at.create(name).map_err(|_| UNSAFE)
}

/// What was done to keep a new git folder over a stop of the computer, in order.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// The file or folder with this number was written out.
    Settled(u64),
    /// The new git folder took the place of the old one.
    Exchanged,
}

#[cfg(test)]
thread_local! {
    pub(super) static STEPS: std::cell::RefCell<Vec<Step>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Writes out an open file.
fn settled_file(file: &File) -> Result<(), &'static str> {
    #[cfg(test)]
    noted(folder::about(file))?;
    folder::flush(file).map_err(|_| UNSAFE)
}

/// Writes out the names in an open folder.
pub(super) fn settled(at: &Below) -> Result<(), &'static str> {
    #[cfg(test)]
    noted(at.about())?;
    at.flush().map_err(|_| UNSAFE)
}

/// Tells a row that what an open file or folder is was written out.
#[cfg(test)]
fn noted(about: std::io::Result<folder::About>) -> Result<(), &'static str> {
    let number = about.map_err(|_| UNSAFE)?.number;
    STEPS.with_borrow_mut(|steps| steps.push(Step::Settled(number)));
    Ok(())
}

/// Writes out the names in a folder the host made and in every folder below it, each after
/// those below it.
pub(super) fn settled_below(at: &Below) -> Result<(), &'static str> {
    for (name, kind) in entries(at)? {
        if kind == Kind::Folder {
            settled_below(&inside(at, name)?.ok_or(UNSAFE)?)?;
        }
    }
    settled(at)
}

/// Has the disk keep everything written out before, past its own cache.
pub(super) fn kept(at: &Below) -> Result<(), &'static str> {
    at.flush_through().map_err(|_| UNSAFE)
}

/// Writes a new file, never over or through an entry that is there.
pub(in crate::agents) fn write(
    at: &Below,
    name: impl AsRef<[u8]>,
    bytes: &[u8],
) -> Result<(), &'static str> {
    let mut file = new(at, name.as_ref())?;
    file.write_all(bytes).map_err(|_| UNSAFE)?;
    settled_file(&file)
}

/// Copies the bytes of a plain file, when there is one, into a new one of the same name, in pieces.
/// Inputs: the folders, the name and whether the time for the work is over, asked for each piece.
pub(super) fn copy(
    from: &Below,
    to: &Below,
    name: &[u8],
    over: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    let Some(mut file) = plain(from, name)? else {
        return Ok(());
    };
    let mut made = new(to, name)?;
    let mut piece = vec![0; PIECE_BYTES];
    loop {
        in_time(over)?;
        match file.read(&mut piece) {
            Ok(0) => return settled_file(&made),
            Ok(read) => made.write_all(&piece[..read]).map_err(|_| UNSAFE)?,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(UNSAFE),
        }
    }
}

/// [`copy`] for a file that no work makes larger than [`KEPT_BYTES_MAX`], refused above that.
pub(in crate::agents) fn copy_small(
    from: &Below,
    to: &Below,
    name: &[u8],
    over: &dyn Fn() -> bool,
) -> Result<(), &'static str> {
    let size = plain(from, name)?.map(|file| file.metadata().map(|found| found.len()));
    let size = size.transpose().map_err(|_| UNSAFE)?.unwrap_or_default();
    if size > KEPT_BYTES_MAX {
        eprintln!("{UNSAFE} a file of {size} bytes in the git folder");
        return Err(UNSAFE);
    }
    copy(from, to, name, over)
}

/// Whether two open folders are one.
pub(super) fn same(one: &Below, other: &Below) -> bool {
    one.same_folder(other).unwrap_or(false)
}
