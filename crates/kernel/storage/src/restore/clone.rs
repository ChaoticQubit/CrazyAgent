use crate::StorageError;
use std::fs::File;

#[cfg(all(test, target_vendor = "apple"))]
mod tests;

/// How a kept copy of engine.db was made: by a clone that matches a fresh private file, or
/// not at all, so the caller makes it the way it did before clones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    Cloned,
    Fallback,
}

/// The steps of a clone a row can stand in for: the clone call itself, a step after the
/// extended attributes are stripped, and a step before a mismatched clone is unlinked.
/// Each gets the source or the clone and the 0700 folder with the clone's name.
pub(crate) struct Seam<'a> {
    pub clone: &'a dyn Fn(&File, &File, &str) -> std::io::Result<()>,
    pub after_strip: &'a dyn Fn(&File),
    pub before_unlink: &'a dyn Fn(&File, &str),
}

/// The seam every restore runs with: the real clone call, and no step after the strip or
/// before the unlink. Input: none. Output: the seam.
pub(crate) fn real() -> Seam<'static> {
    Seam {
        clone: &clone_at,
        after_strip: &|_| {},
        before_unlink: &|_, _| {},
    }
}

/// Clones `src` as `name` in the folder `dir` without following a link, or refuses where
/// the platform has no clone. Inputs: the source, the folder and the name. Output: Ok once
/// the clone exists, or the call's error, with nothing made.
fn clone_at(src: &File, dir: &File, name: &str) -> std::io::Result<()> {
    let _ = (src, dir, name);
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

/// Keeps engine.db as `name` in the 0700 folder `dir` by a clone of the held file `src`,
/// which must end equal to a fresh private file there with the extended attribute names in
/// `baseline`, or is unlinked for the fallback. Inputs: the source, the folder, the name,
/// the baseline names and the seam. Output: how the copy was made, or the refusal.
pub(crate) fn clone_kept(
    src: &File,
    dir: &File,
    name: &str,
    baseline: &[Vec<u8>],
    seam: &Seam<'_>,
) -> Result<Kept, StorageError> {
    let _ = (src, dir, name, baseline, seam);
    Ok(Kept::Fallback)
}
