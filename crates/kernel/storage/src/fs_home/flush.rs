use super::copy::CopyBounds;
use super::platform::TargetFolder;
#[cfg(unix)]
use super::platform::Tree;
use super::walk::Spot;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(all(test, unix))]
mod tests;

#[cfg(feature = "test-support")]
type Step = Box<dyn FnMut() -> io::Result<()>>;

#[cfg(feature = "test-support")]
thread_local! {
    static BEFORE_EACH: std::cell::RefCell<Option<Step>> = const { std::cell::RefCell::new(None) };
}

/// Sets what each flush on this thread does first, so a row can look at both folders then,
/// or fail the flush. Input: the step, whose error the flush gives.
#[cfg(feature = "test-support")]
pub fn before_each_for_test(step: impl FnMut() -> io::Result<()> + 'static) {
    BEFORE_EACH.with(|slot| *slot.borrow_mut() = Some(Box::new(step)));
}

/// Puts a placed copy on disk, so that a power cut after it finds the copy whole: every file
/// and folder in it, then the folder holding it, whose flush also keeps the copy's name.
/// Nothing is skipped and no link is followed. Inputs: the copy and the bounds of the walk.
/// Output: Ok, or the first I/O error, logged without a path; then nothing may be removed.
pub(super) fn flush(copy: Spot<'_>, bounds: CopyBounds) -> io::Result<()> {
    flush_all(copy, bounds).inspect_err(|error| {
        let errno = error.raw_os_error().unwrap_or(0);
        eprintln!("home_move_not_flushed errno={errno}");
    })
}

/// The flushes of [`flush`]. Inputs and output as [`flush`], nothing logged.
fn flush_all(copy: Spot<'_>, bounds: CopyBounds) -> io::Result<()> {
    #[cfg(feature = "test-support")]
    BEFORE_EACH.with(|slot| slot.borrow_mut().as_mut().map_or(Ok(()), |step| step()))?;
    #[cfg(target_os = "linux")]
    copy.folder.flush_drive()?;
    let root = copy.folder.below(copy.name)?;
    let mut stack = vec![(PathBuf::new(), 0usize)];
    let mut entries = 0u64;
    while let Some((below, depth)) = stack.pop() {
        let folder = TargetFolder::open(&root, &below)?;
        for name in folder.names()? {
            let name = name?;
            entries += 1;
            if entries > bounds.entries || depth > bounds.depth {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            let entry = folder.entry(&name)?;
            folder.flush(&name, &entry)?;
            if entry.is_dir() {
                stack.push((below.join(name), depth + 1));
            }
        }
    }
    assert!(entries <= bounds.entries);
    let holder = copy.folder.folder();
    holder.flush(copy.name, &holder.entry(copy.name)?)?;
    copy.folder.flush_last()
}

/// Puts a copy the engine's own walk placed on disk, as [`flush`] does. Inputs: the open
/// folder holding the copy, the copy's name there, and the most entries and folder levels to
/// walk. Output: Ok, or the I/O error.
#[cfg(unix)]
pub fn flush_copy(
    folder: &std::fs::File,
    name: &OsStr,
    (entries, depth): (u64, usize),
) -> io::Result<()> {
    let folder = Tree::held(&folder.try_clone()?.into(), Path::new(""))?;
    let copy = Spot {
        folder: &folder,
        name,
    };
    flush(copy, CopyBounds { entries, depth })
}

/// Refuses the engine's own walk on Windows, which holds no handle to flush, so a source it
/// copied is kept. Inputs: the folder, the name and the bounds, unused. Output: the error.
#[cfg(windows)]
pub fn flush_copy(_: &Path, _: &OsStr, _: (u64, usize)) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
