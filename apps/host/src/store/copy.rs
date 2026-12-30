use super::{BUSY, DAMAGED, or, refused};
use crate::layout::{private_dirs, private_folder};
use kernel_storage::StorageError;
use kernel_storage::migrations::BACKUPS;
use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};
use std::fs;
use std::io::{self, BufRead as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The refusal of an older store that no copy could be made of.
pub(super) const COPY: &str = "host_store_copy";

/// The name of a copy whose change of the store has not ended. The change it was made for
/// never came to be when it is found later, so the store still holds all that it does.
const UNFINISHED: &str = "unfinished.db";

/// How many named copies there can be.
const KEPT: usize = 3;

/// The digits a copy's name gives its time in, so the names sort by it.
const TIME_DIGITS: usize = 13;

/// A whole copy of the store as it was before a change of it. Dropping it removes the copy,
/// unless it was [kept](Copy::keep).
pub(super) struct Copy {
    path: PathBuf,
    kept: bool,
}

impl Copy {
    /// Copies the store through SQLite, so what its write-ahead log holds is in it, to a file
    /// only this user can read, and checks the copy, which needs no other file. No other
    /// connection may write to the store meanwhile. Input: the store's path. Output: the copy.
    ///
    /// # Errors
    ///
    /// `host_store_copy` when the folder of the copies is a link or shared, or the copy cannot
    /// be written, and `host_store_damaged` when the store is.
    pub(super) fn take(store: &Path) -> Result<Self, StorageError> {
        let folder = store.with_file_name(BACKUPS);
        make_folder(&folder).map_err(|_| refused(COPY))?;
        let path = folder.join(UNFINISHED);
        clear(&path).map_err(|_| refused(COPY))?;
        private_file(&path).map_err(|_| refused(COPY))?;
        let copy = Self { path, kept: false };
        copy.fill(store)?;
        Ok(copy)
    }

    fn fill(&self, store: &Path) -> Result<(), StorageError> {
        let unshared = OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let from = Connection::open_with_flags(store, OpenFlags::SQLITE_OPEN_READ_ONLY | unshared)
            .map_err(or(COPY))?;
        from.busy_timeout(BUSY).map_err(or(COPY))?;
        let mut to =
            Connection::open_with_flags(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE | unshared)
                .map_err(or(COPY))?;
        let done = Backup::new(&from, &mut to)
            .and_then(|copying| copying.step(-1))
            .map_err(or(COPY))?;
        if done != StepResult::Done {
            return Err(refused(COPY));
        }
        for alone in ["locking_mode=EXCLUSIVE", "journal_mode=DELETE"] {
            to.query_row(&format!("PRAGMA {alone}"), [], |_| Ok(()))
                .map_err(or(COPY))?;
        }
        let sound: String = to
            .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
            .map_err(or(COPY))?;
        if sound != "ok" {
            return Err(refused(DAMAGED));
        }
        to.close().map_err(|(_, error)| or(COPY)(error))
    }

    /// Gives the copy its lasting name, `engine-<time>-v<version>.db`, one no other copy has
    /// and that sorts after them all, and puts the name on the disk. Room is made first: each
    /// copy that holds the same bytes goes, so attempts on a store that did not change leave
    /// one copy, then the oldest that would make more than [`KEPT`], never the newest of an
    /// older version. A removal that fails is only reported. Input: the version the copied
    /// store is at.
    ///
    /// # Errors
    ///
    /// `host_store_copy`; the copy is removed.
    pub(super) fn name(&mut self, version: i64) -> Result<(), StorageError> {
        let folder = self.path.parent().expect("a copy lies in its folder");
        if let Err(error) = make_room(folder, &self.path, version) {
            eprintln!("host_store_copies_not_dropped {error}");
        }
        let named = after_the_last(folder)
            .map(|time| folder.join(format!("engine-{time:0TIME_DIGITS$}-v{version}.db")))
            .and_then(|named| fs::rename(&self.path, &named).map(|()| named))
            .map_err(|_| refused(COPY))?;
        self.path = named;
        flush(self.path.parent().expect("a copy lies in its folder")).map_err(|_| refused(COPY))
    }

    /// Lets the copy stay when this value goes.
    pub(super) fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        if !self.kept {
            let _ = clear(&self.path);
        }
    }
}

/// The folder of the copies, made when missing. Input: its path. Output: Ok, or the failure,
/// which a folder that is a link or that others can reach is too.
fn make_folder(folder: &Path) -> io::Result<()> {
    match private_dirs().create(folder) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        Ok(()) | Err(_) => {}
    }
    match private_folder(folder)? {
        true => Ok(()),
        false => Err(io::ErrorKind::PermissionDenied.into()),
    }
}

/// Makes an empty file only this user can open, where there is nothing. Input: its path.
fn private_file(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut fresh = fs::OpenOptions::new();
        fresh.write(true).create_new(true).mode(0o600);
        fresh.open(path).map(drop)
    }
    #[cfg(windows)]
    {
        crazyagent_win_sandbox::private::file(path, true).map(drop)
    }
}

/// Removes a copy and the files SQLite keeps beside one it has open; a link is removed itself,
/// never what it names. Input: the copy's path.
fn clear(path: &Path) -> io::Result<()> {
    for end in ["", "-journal", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        match fs::remove_file(PathBuf::from(name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            Ok(()) | Err(_) => {}
        }
    }
    Ok(())
}

/// Puts the names in a folder on the disk; Windows has no such call and needs none.
fn flush(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(folder)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = folder;
    Ok(())
}

/// The time and version a copy's name gives, none for a file with any other name.
fn named_as(name: &str) -> Option<(u64, i64)> {
    let (time, version) = name
        .strip_prefix("engine-")?
        .strip_suffix(".db")?
        .split_once("-v")?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if time.len() != TIME_DIGITS || !digits(time) || !digits(version) {
        return None;
    }
    time.parse().ok().zip(version.parse().ok())
}

/// The named copies in a folder, oldest first. Output: each one's time, version and path.
fn copies(folder: &Path) -> io::Result<Vec<(u64, i64, PathBuf)>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if let Some((time, version)) = entry.file_name().to_str().and_then(named_as) {
            found.push((time, version, entry.path()));
        }
    }
    found.sort();
    Ok(found)
}

/// Now in milliseconds, or one more than the newest copy's time where the clock was set back.
fn after_the_last(folder: &Path) -> io::Result<u64> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_millis()).ok())
        .unwrap_or(0);
    let last = copies(folder)?.pop();
    Ok(last.map_or(now, |(time, ..)| now.max(time + 1)))
}

/// Removes the named copies that the one about to be named makes needless: those with the
/// same bytes, then the oldest, so that with it there are at most [`KEPT`]. The newest copy of
/// a version older than the one being copied stays: it is the store as it was before the change
/// that made this version. Inputs: the folder, the copy without a name and its version.
/// Output: Ok, or the first failure.
fn make_room(folder: &Path, unnamed: &Path, version: i64) -> io::Result<()> {
    let mut others = Vec::new();
    for (_, of, path) in copies(folder)? {
        match same_bytes(&path, unnamed)? {
            true => clear(&path)?,
            false => others.push((of, path)),
        }
    }
    let before = others.iter().rposition(|(of, _)| *of < version);
    let stays = before.map(|at| others.remove(at));
    let beyond = others
        .len()
        .saturating_sub(KEPT - 1 - usize::from(stays.is_some()));
    others
        .iter()
        .take(beyond)
        .try_for_each(|(_, path)| clear(path))
}

/// Whether a file, itself and not one it links to, holds the bytes of another.
fn same_bytes(one: &Path, other: &Path) -> io::Result<bool> {
    let found = fs::symlink_metadata(one)?;
    if !found.is_file() || found.len() != fs::metadata(other)?.len() {
        return Ok(false);
    }
    let mut one = io::BufReader::new(fs::File::open(one)?);
    let mut other = io::BufReader::new(fs::File::open(other)?);
    loop {
        let (mine, theirs) = (one.fill_buf()?, other.fill_buf()?);
        let both = mine.len().min(theirs.len());
        if both == 0 {
            return Ok(mine.len() == theirs.len());
        }
        if mine[..both] != theirs[..both] {
            return Ok(false);
        }
        one.consume(both);
        other.consume(both);
    }
}
