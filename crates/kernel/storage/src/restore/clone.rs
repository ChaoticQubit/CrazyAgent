#[cfg(target_vendor = "apple")]
use crate::StorageError;
#[cfg(target_vendor = "apple")]
use crate::migrations::PROBE;
use std::fs::File;

#[cfg(all(test, target_vendor = "apple"))]
mod tests;

/// The extended attributes a file carries, by name, with their values.
#[cfg(target_vendor = "apple")]
pub(crate) type Xattrs = std::collections::BTreeMap<Vec<u8>, Vec<u8>>;

/// How a kept copy of engine.db was made: by a clone that matches a fresh private file, or
/// not at all, so the caller makes it the way it did before clones.
#[cfg(target_vendor = "apple")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    Cloned,
    Fallback,
}

/// The steps of a clone a row can stand in for: the clone call itself, a step after the
/// extended attributes are stripped, and a step before a mismatched clone is unlinked.
/// Each gets the source or the clone and the 0700 folder with the clone's name.
#[cfg_attr(not(target_vendor = "apple"), expect(dead_code))]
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
    #[cfg(target_vendor = "apple")]
    return rustix::fs::fclonefileat(src, dir, name, rustix::fs::CloneFlags::NOFOLLOW)
        .map_err(Into::into);
    #[cfg(not(target_vendor = "apple"))]
    {
        let _ = (src, dir, name);
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
    }
}

/// What a fresh private file in `dir` carries: a 0600 probe file is made there, its
/// extended attributes are read, and it is unlinked once its name is still that file.
/// Input: the folder. Output: the attributes, or `storage_restore_failed` for any failed
/// step, the unlink included.
#[cfg(target_vendor = "apple")]
pub(crate) fn fresh_xattrs(dir: &File) -> Result<Xattrs, StorageError> {
    use rustix::fs::{Mode, OFlags};
    let probe = File::from(
        rustix::fs::openat(
            dir,
            PROBE,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )
        .map_err(super::restore_failed)?,
    );
    let found = xattrs(&probe);
    let unlinked = unlink_same(dir, PROBE, &probe);
    let found = found?;
    unlinked?;
    Ok(found)
}

/// Keeps engine.db as `name` in the 0700 folder `dir` by a clone of the held file `src`.
/// The clone must end equal to a fresh private file there: regular, one link, ours, no
/// flags, mode 0600 and no extended attribute beyond `baseline`, each with its value; it is
/// then synced by `sync`. Otherwise it is unlinked for the fallback. Output: how the copy
/// was made, or the refusal.
#[cfg(target_vendor = "apple")]
pub(crate) fn clone_kept(
    src: &File,
    dir: &File,
    name: &str,
    baseline: &Xattrs,
    seam: &Seam<'_>,
    sync: fn(&File) -> std::io::Result<()>,
) -> Result<Kept, StorageError> {
    use rustix::fs::{Mode, OFlags};
    if (seam.clone)(src, dir, name).is_err() {
        return Ok(Kept::Fallback);
    }
    let clone = File::from(
        rustix::fs::openat(
            dir,
            name,
            OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(super::restore_failed)?,
    );
    if !matches_fresh(&clone, baseline, seam)? {
        (seam.before_unlink)(dir, name);
        unlink_same(dir, name, &clone)?;
        return Ok(Kept::Fallback);
    }
    sync(&clone).map_err(super::restore_failed)?;
    Ok(Kept::Cloned)
}

/// Flushes a file's data to the drive as fsync does, without asking the drive to empty its
/// own cache. Input: the file. Output: Ok once flushed.
#[cfg(target_vendor = "apple")]
pub(crate) fn plain_sync(file: &File) -> std::io::Result<()> {
    rustix::fs::fsync(file).map_err(Into::into)
}

/// Whether an opened clone equals a fresh private file once its extended attributes beyond
/// `baseline` are stripped and its mode is set to 0600. Inputs: the clone, the baseline and
/// the seam. Output: the answer, or `storage_restore_failed` for a failed read or chmod.
#[cfg(target_vendor = "apple")]
fn matches_fresh(clone: &File, baseline: &Xattrs, seam: &Seam<'_>) -> Result<bool, StorageError> {
    use std::os::unix::ffi::OsStrExt;
    let found = rustix::fs::fstat(clone).map_err(super::restore_failed)?;
    let regular =
        rustix::fs::FileType::from_raw_mode(found.st_mode) == rustix::fs::FileType::RegularFile;
    if !regular
        || found.st_nlink != 1
        || found.st_uid != rustix::process::getuid().as_raw()
        || found.st_flags != 0
    {
        return Ok(false);
    }
    for name in xattrs(clone)?.keys() {
        if !baseline.contains_key(name)
            && rustix::fs::fremovexattr(clone, std::ffi::OsStr::from_bytes(name)).is_err()
        {
            return Ok(false);
        }
    }
    (seam.after_strip)(clone);
    let left = xattrs(clone)?;
    if left
        .iter()
        .any(|(name, value)| baseline.get(name) != Some(value))
    {
        return Ok(false);
    }
    rustix::fs::fchmod(clone, rustix::fs::Mode::from_raw_mode(0o600))
        .map_err(super::restore_failed)?;
    let after = rustix::fs::fstat(clone).map_err(super::restore_failed)?;
    Ok(u32::from(after.st_mode) == 0o100_600)
}

/// The extended attributes of an open file with their values. Input: the file. Output:
/// them, or `storage_restore_failed` for a failed read.
#[cfg(target_vendor = "apple")]
fn xattrs(file: &File) -> Result<Xattrs, StorageError> {
    use std::os::unix::ffi::OsStrExt;
    let size = rustix::fs::flistxattr(file, &mut [0_u8; 0][..]).map_err(super::restore_failed)?;
    let mut list = vec![0_u8; size];
    let listed = rustix::fs::flistxattr(file, &mut list[..]).map_err(super::restore_failed)?;
    list.truncate(listed);
    let mut found = Xattrs::new();
    for name in list
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
    {
        let named = std::ffi::OsStr::from_bytes(name);
        let size = rustix::fs::fgetxattr(file, named, &mut [0_u8; 0][..])
            .map_err(super::restore_failed)?;
        let mut value = vec![0_u8; size];
        let read =
            rustix::fs::fgetxattr(file, named, &mut value[..]).map_err(super::restore_failed)?;
        value.truncate(read);
        found.insert(name.to_vec(), value);
    }
    Ok(found)
}

/// Unlinks `name` in `dir` only while it is still the open `file`, by device and inode, so
/// a file put at that name by anyone else is never removed. Inputs: the folder, the name
/// and the file. Output: Ok once unlinked, or `storage_restore_failed`.
#[cfg(target_vendor = "apple")]
fn unlink_same(dir: &File, name: &str, file: &File) -> Result<(), StorageError> {
    let opened = rustix::fs::fstat(file).map_err(super::restore_failed)?;
    let named = rustix::fs::statat(dir, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
        .map_err(super::restore_failed)?;
    if (opened.st_dev, opened.st_ino) != (named.st_dev, named.st_ino) {
        return Err(super::restore_failed(
            "a kept copy's file name no longer names the file it made",
        ));
    }
    rustix::fs::unlinkat(dir, name, rustix::fs::AtFlags::empty()).map_err(super::restore_failed)
}
