use std::io;
use std::path::{Path, PathBuf};

/// Whether this system can hold every name of a path with `/` between its names.
///
/// # Errors
///
/// On Windows, [`io::ErrorKind::InvalidInput`] naming a name that is not text, that Windows would
/// respell, or that it takes for a device or a stream.
#[cfg(windows)]
pub fn holds(path: &[u8]) -> io::Result<()> {
    super::windows::parts(path).map(drop)
}

/// Whether this system can hold every name of a path with `/` between its names, which on this
/// one every name can.
///
/// # Errors
///
/// None here.
#[cfg(unix)]
pub fn holds(_path: &[u8]) -> io::Result<()> {
    Ok(())
}

/// A path of names with `/` between them, as [`super::Below`] takes and lists them, in the form
/// this system has for one.
///
/// # Errors
///
/// None here.
#[cfg(unix)]
pub fn path_of(path: &[u8]) -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(path)))
}

/// A path of names with `/` between them, as [`super::Below`] takes and lists them, in the form
/// this system has for one.
///
/// # Errors
///
/// As [`holds`].
#[cfg(windows)]
pub fn path_of(path: &[u8]) -> io::Result<PathBuf> {
    Ok(super::windows::parts(path)?.into_iter().collect())
}

/// Where a path that a git link file names is once the folder it is in has moved. Inputs: the
/// path's bytes, the folder it was in and the one that is there now. Output: the new path's
/// bytes, or none for a path that is not in the first folder.
///
/// # Errors
///
/// None here.
#[cfg(unix)]
pub fn moved(path: &[u8], from: &Path, to: &Path) -> io::Result<Option<Vec<u8>>> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let below = Path::new(OsStr::from_bytes(path)).strip_prefix(from).ok();
    Ok(below.map(|below| to.join(below).into_os_string().into_vec()))
}

/// Where a path that a git link file names is once the folder it is in has moved. Inputs: the
/// path's bytes, the folder it was in and the one that is there now. Output: the new path's
/// bytes, with `/` between names as git writes them, or none for a path that is not in the first
/// folder.
///
/// # Errors
///
/// [`io::ErrorKind::InvalidInput`] for a path that is not text, a name below the folder that
/// [`holds`] refuses, a new folder that is not text, or either folder in the `\\?\` form, which no
/// line of git is matched against.
#[cfg(windows)]
pub fn moved(path: &[u8], from: &Path, to: &Path) -> io::Result<Option<Vec<u8>>> {
    let text = |found: Option<&str>| {
        let why = "a git link names a path that is not text";
        found
            .map(|found| found.replace('\\', "/"))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, why))
    };
    let verbatim = |folder: &Path| folder.as_os_str().as_encoded_bytes().starts_with(br"\\?\");
    if verbatim(from) || verbatim(to) {
        let why = "a moved folder is named in a form git does not write";
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    let path = text(str::from_utf8(path).ok())?;
    let Ok(below) = Path::new(&path).strip_prefix(from) else {
        return Ok(None);
    };
    holds(below.as_os_str().as_encoded_bytes())?;
    Ok(Some(text(to.join(below).to_str())?.into_bytes()))
}
