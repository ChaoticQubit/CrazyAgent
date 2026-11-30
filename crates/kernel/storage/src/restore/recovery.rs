use super::{
    RECORD_FAILED, RECORD_RESTORED, RECORD_RESTORING, REPLACED, RESTORE_BUSY, RESTORE_RECORD_FILE,
    RESTORE_ROLLBACK_FAILED, alone, read_restore_record, real_database, restore_failed,
    write_restore_record,
};
use crate::StorageError;
use crate::migrations::{
    BACKUPS, CHECKED, CopyCheck, DATABASE, V24_VERSION_MAX, check_copy, error, file_digest, schema,
    stamp,
};
use crate::upgrade::{restore, version};
use rusqlite::{Connection, OpenFlags};
use std::collections::BTreeSet;
use std::os::unix::fs::{DirBuilderExt, FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

#[cfg(test)]
mod tests;

/// The code a recovery action refuses with while the engine, another connection or another
/// recovery action holds engine.db or the restore lock.
pub const PUTBACK_BUSY: &str = "storage_putback_busy";
/// The code a put-back refuses with when the record names no copy, or names one that is gone.
pub const PUTBACK_COPY_MISSING: &str = "storage_putback_copy_missing";
/// The code a put-back refuses with when the named copy fails its check, before any write.
pub const PUTBACK_COPY_FAILED: &str = "storage_putback_copy_failed";
/// The code a recovery action refuses with when engine.db fails the check it needs.
pub const PUTBACK_CHECK_FAILED: &str = "storage_putback_check_failed";
/// The file beside engine.db whose lock one recovery action holds at a time.
pub const RESTORE_LOCK_FILE: &str = "restore.lock";

/// What the recovery screen offers for a restore that did not finish: carry on with the
/// unchanged 2.5 data, finish a restore that wrote the 2.4 data, put the named copy back,
/// or nothing but the backups folder and the code.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Recovery {
    Continue,
    Finished { copy: String },
    PutBack { copy: String },
    Stuck { code: String },
}

/// A record that needs the recovery screen: a rollback that failed, or a restore that
/// started and never recorded how it ended, each with the copy it names when the name is a
/// kept copy's.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Broken {
    RollbackFailed(Option<String>),
    Restoring(Option<String>),
}

impl Broken {
    /// The copy the record names. Output: its folder name, or none.
    fn copy(&self) -> Option<&str> {
        match self {
            Broken::RollbackFailed(copy) | Broken::Restoring(copy) => copy.as_deref(),
        }
    }
}

/// Reads the record of the engine at `root` as a broken one, as the engine start refuses
/// it: any line that starts with `restoring` or with `failed storage_restore_rollback_failed`.
/// Anything after that other than one kept copy's name counts as no name. Input: the root.
/// Output: the record, or none for any other.
fn broken_record(root: &Path) -> Option<Broken> {
    let line = read_restore_record(root)?;
    let mut words = line.split(' ');
    let restoring = match words.next()? {
        RECORD_RESTORING => true,
        RECORD_FAILED if words.next() == Some(RESTORE_ROLLBACK_FAILED) => false,
        _ => return None,
    };
    let copy = match (words.next(), words.next()) {
        (Some(word), None) if copy_name(word) => Some(word.to_owned()),
        _ => None,
    };
    Some(match restoring {
        true => Broken::Restoring(copy),
        false => Broken::RollbackFailed(copy),
    })
}

/// Whether a word is a kept copy's folder name: `replaced-` and a time of letters and
/// digits. Input: the word. Output: the answer.
pub fn copy_name(word: &str) -> bool {
    word.strip_prefix(REPLACED)
        .and_then(|rest| rest.strip_prefix('-'))
        .is_some_and(|time| !time.is_empty() && time.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The restore locks this process holds now, by the lock file's device and inode. Every
/// lock of one file shares one descriptor, so this set is what refuses a second thread.
static HOLDING: Mutex<BTreeSet<(rustix::fs::Dev, u64)>> = Mutex::new(BTreeSet::new());

/// The restore lock held for one recovery action, on the descriptor this process keeps for
/// the lock file for its whole life. Dropping it unlocks that descriptor's open file, which
/// a process spawned meanwhile may share until its exec, then always frees the key: a lock
/// an unlock left held is on that same open file, so the next lock here takes it again.
struct RestoreLock {
    file: Arc<std::fs::File>,
    key: (rustix::fs::Dev, u64),
}

impl Drop for RestoreLock {
    fn drop(&mut self) {
        while rustix::fs::flock(&*self.file, rustix::fs::FlockOperation::Unlock)
            == Err(rustix::io::Errno::INTR)
        {}
        let mut holding = HOLDING.lock().unwrap_or_else(PoisonError::into_inner);
        let freed = holding.remove(&self.key);
        assert!(freed, "a held restore lock has its key in the set");
    }
}

/// The refusal for a restore lock that could not be taken: busy only when another holds
/// it, the cause itself for any other failure. Input: the flock's error. Output: the error.
fn lock_refusal(cause: rustix::io::Errno) -> StorageError {
    match cause == rustix::io::Errno::WOULDBLOCK {
        true => error(PUTBACK_BUSY),
        false => restore_failed(cause),
    }
}

/// Takes the restore lock beside engine.db without waiting: a private file this user owns,
/// made without following a link, then held through the descriptor this process keeps for
/// it. Input: the engine root. Output: the held lock, `storage_putback_busy` while another
/// process or thread holds it, or `storage_restore_failed` with the cause of any other error.
fn locked(root: &Path) -> Result<RestoreLock, StorageError> {
    let name = root.join(RESTORE_LOCK_FILE);
    drop(
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
            .open(&name)
            .map_err(restore_failed)?,
    );
    let file = crate::held_files::held_file(rustix::fs::CWD, &name).map_err(restore_failed)?;
    let stat = rustix::fs::fstat(&*file).map_err(restore_failed)?;
    let key = (stat.st_dev, stat.st_ino);
    let mut holding = HOLDING.lock().unwrap_or_else(PoisonError::into_inner);
    if !holding.insert(key) {
        return Err(error(PUTBACK_BUSY));
    }
    if let Err(cause) =
        rustix::fs::flock(&*file, rustix::fs::FlockOperation::NonBlockingLockExclusive)
    {
        let freed = holding.remove(&key);
        assert!(freed);
        return Err(lock_refusal(cause));
    }
    Ok(RestoreLock { file, key })
}

/// Holds the restore lock and engine.db alone for one recovery action. Input: the database
/// path. Output: both, or `storage_putback_busy` while anything else holds either.
fn held(path: &Path) -> Result<(RestoreLock, Connection), StorageError> {
    let root = path
        .parent()
        .ok_or_else(|| restore_failed("the database has no folder"))?;
    let lock = locked(root)?;
    let db = alone(path).map_err(|cause| match cause.0 == RESTORE_BUSY {
        true => error(PUTBACK_BUSY),
        false => cause,
    })?;
    Ok((lock, db))
}

/// Checks engine.db on its held connection: SQLite's integrity check must pass. Input: the
/// connection. Output: its version, or `storage_putback_check_failed`.
fn intact(db: &Connection) -> Result<i64, StorageError> {
    let integrity: String = db
        .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))
        .map_err(check_failed)?;
    if integrity != "ok" {
        return Err(check_failed(format!(
            "engine.db failed its integrity check: {integrity}"
        )));
    }
    version(db).map_err(|cause| check_failed(cause.0))
}

/// Builds a check refusal. Input: the cause. Output: `storage_putback_check_failed` with it.
fn check_failed(cause: impl std::fmt::Display) -> StorageError {
    error(format!("{PUTBACK_CHECK_FAILED}: {cause}"))
}

/// Builds a copy refusal. Input: the cause. Output: `storage_putback_copy_failed` with it.
fn copy_failed(cause: impl std::fmt::Display) -> StorageError {
    error(format!("{PUTBACK_COPY_FAILED}: {cause}"))
}

/// Checks the named kept copy before anything reads it as 2.5 data: a folder, not a link,
/// under backups/, whose engine.db still matches the digest its `checked` marker holds,
/// passes `check_copy` and reads a 2.5 version. Inputs: the engine root and the copy's name.
/// Output: its folder, version and schema, or the missing or failed refusal.
pub(super) fn usable(root: &Path, name: &str) -> Result<(PathBuf, i64, Vec<String>), StorageError> {
    assert!(copy_name(name));
    let folder = root.join(BACKUPS).join(name);
    let is_folder = std::fs::symlink_metadata(&folder).is_ok_and(|found| found.is_dir());
    if !is_folder {
        return Err(error(PUTBACK_COPY_MISSING));
    }
    let copy = folder.join(DATABASE);
    let marker = std::fs::read(folder.join(CHECKED)).map_err(copy_failed)?;
    let found = file_digest(&copy).map_err(|cause| copy_failed(cause.0))?;
    if marker != found.as_bytes() {
        return Err(copy_failed(
            "the copy does not match the digest it was kept with",
        ));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let opened = Connection::open_with_flags(&copy, flags).map_err(copy_failed)?;
    check_copy(&opened, &copy).map_err(|cause| copy_failed(cause.0))?;
    let found = version(&opened).map_err(|cause| copy_failed(cause.0))?;
    if found <= V24_VERSION_MAX {
        return Err(copy_failed("the copy is not 2.5 data"));
    }
    let rows = schema(&opened).map_err(|cause| copy_failed(cause.0))?;
    Ok((folder, found, rows))
}

/// What the recovery screen offers for the engine at `path`, read under the restore lock with
/// engine.db held alone and written nowhere. A restoring record over data that passes its
/// check offers continue at a 2.5 version and finish at a 2.4 one; a rollback that failed,
/// or a restoring record over data that fails, offers the put-back of a usable named copy.
/// Input: the database path. Output: the offer, none for any other record, or busy.
pub fn recovery(path: &Path) -> Result<Option<Recovery>, StorageError> {
    let path = &real_database(path)?;
    let root = path
        .parent()
        .ok_or_else(|| restore_failed("the database has no folder"))?;
    let (_lock, db) = held(path)?;
    let Some(broken) = broken_record(root) else {
        return Ok(None);
    };
    let live = match broken {
        Broken::Restoring(_) => intact(&db).ok(),
        Broken::RollbackFailed(_) => None,
    };
    let offer = match (live, broken.copy()) {
        (Some(found), _) if found > V24_VERSION_MAX => Recovery::Continue,
        (Some(_), Some(copy)) => Recovery::Finished { copy: copy.into() },
        (_, None) => Recovery::Stuck {
            code: PUTBACK_COPY_MISSING.into(),
        },
        (None, Some(copy)) => match usable(root, copy) {
            Ok(_) => Recovery::PutBack { copy: copy.into() },
            Err(cause) => Recovery::Stuck {
                code: code(&cause).into(),
            },
        },
    };
    Ok(Some(offer))
}

/// The code a refusal starts with. Input: the refusal. Output: its first word.
fn code(cause: &StorageError) -> &str {
    cause.0.split(':').next().unwrap_or(&cause.0)
}

/// Puts the copy the record names back over engine.db, checked as
/// [`put_back_with`] says with `check_copy`. Input: the database path. Output: the folder
/// that keeps the data it replaced.
pub fn put_back(path: &Path) -> Result<PathBuf, StorageError> {
    let path = &real_database(path)?;
    put_back_with(path, check_copy, |_| {})
}

/// Puts the copy back under the restore lock, with engine.db held alone: the record is read
/// under the lock, the copy it names passes its check before any write, engine.db is kept as
/// it is in a new `replaced-<time>` folder through the file this process holds open for
/// good, which must still be the named engine.db once held, the copy is restored over it on
/// the held connection and checked against it with `check`, and only then is the record
/// removed; no path closes a descriptor of engine.db. Inputs: the
/// database path, the check and a step run on the root before the lock. Output: the folder
/// that keeps the replaced data, or the refusal with the record as it was.
pub(super) fn put_back_with(
    path: &Path,
    check: CopyCheck,
    before_lock: fn(&Path),
) -> Result<PathBuf, StorageError> {
    let root = path
        .parent()
        .ok_or_else(|| restore_failed("the database has no folder"))?;
    before_lock(root);
    let live = crate::held_files::held_file(rustix::fs::CWD, path).map_err(restore_failed)?;
    let (_lock, mut db) = held(path)?;
    same_file(&live, path)?;
    let name = broken_record(root)
        .and_then(|broken| broken.copy().map(str::to_owned))
        .ok_or_else(|| error(PUTBACK_COPY_MISSING))?;
    let (source, found, rows) = usable(root, &name)?;
    let saved = keep_live(&live, root, SystemTime::now(), &super::clone::real())?;
    restore(&mut db, &source, found, &rows).map_err(|cause| check_failed(cause.0))?;
    check(&db, &source.join(DATABASE)).map_err(|cause| check_failed(cause.0))?;
    clear(root)?;
    assert!(saved.starts_with(root.join(BACKUPS)));
    Ok(saved)
}

/// Refuses a live file that is no longer engine.db: the name must still be the same
/// device and inode as the held file taken before the hold. Inputs: the held file and the
/// database path. Output: Ok, or `storage_restore_failed`.
pub(super) fn same_file(live: &std::fs::File, path: &Path) -> Result<(), StorageError> {
    let opened = rustix::fs::fstat(live).map_err(restore_failed)?;
    let named = rustix::fs::statat(rustix::fs::CWD, path, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
        .map_err(restore_failed)?;
    let regular =
        rustix::fs::FileType::from_raw_mode(named.st_mode) == rustix::fs::FileType::RegularFile;
    if (opened.st_dev, opened.st_ino) != (named.st_dev, named.st_ino) || !regular {
        return Err(restore_failed("engine.db was replaced before it was held"));
    }
    Ok(())
}

/// Keeps engine.db's bytes as they are in a new 0700 `replaced-<UTC time>` folder before a
/// put-back writes, so it can be undone by hand, by [`live_copy`], then syncs the folder in
/// full. No descriptor of engine.db is closed and no shared file offset moves. The copy is
/// not checked, since the data may fail any check, so it gets no `checked` marker. Inputs:
/// the held file, the root, the time and the clone seam. Output: the folder.
pub(super) fn keep_live(
    live: &std::fs::File,
    root: &Path,
    now: SystemTime,
    seam: &super::clone::Seam<'_>,
) -> Result<PathBuf, StorageError> {
    let taken = stamp(now).map_err(|cause| restore_failed(cause.0))?;
    let target = root.join(BACKUPS).join(format!("{REPLACED}-{taken}"));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&target)
        .map_err(restore_failed)?;
    let made = live_copy(live, &target, seam).and_then(|()| {
        std::fs::File::open(&target)
            .and_then(|folder| folder.sync_all())
            .map_err(restore_failed)
    });
    if let Err(cause) = made {
        let _ = std::fs::remove_dir_all(&target);
        return Err(cause);
    }
    Ok(target)
}

/// Writes engine.db's bytes as engine.db in the folder `target`, synced in full: on Apple
/// by [`super::clone::clone_kept`] from the held file against what a fresh private file
/// there carries; otherwise, or when the clone falls back, by [`read_copy`]. Inputs: the
/// held file, the folder and the seam. Output: Ok once the copy is on disk, or the refusal.
fn live_copy(
    live: &std::fs::File,
    target: &Path,
    seam: &super::clone::Seam<'_>,
) -> Result<(), StorageError> {
    #[cfg(target_vendor = "apple")]
    {
        use super::clone::{Kept, clone_kept, fresh_xattrs};
        let dir = std::fs::File::open(target).map_err(restore_failed)?;
        let baseline = fresh_xattrs(&dir)?;
        let sync: fn(&std::fs::File) -> std::io::Result<()> = std::fs::File::sync_all;
        if clone_kept(live, &dir, DATABASE, &baseline, seam, sync)? == Kept::Cloned {
            return Ok(());
        }
    }
    #[cfg(not(target_vendor = "apple"))]
    let _ = seam;
    read_copy(live, &target.join(DATABASE)).map_err(restore_failed)
}

/// Copies the held file's bytes into a new 0600 file at `copy`, read by position, and
/// syncs it in full. Inputs: the held file and the new path. Output: Ok once synced.
fn read_copy(live: &std::fs::File, copy: &Path) -> std::io::Result<()> {
    let mut kept = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(copy)?;
    let mut buffer = vec![0_u8; 64 * 1024];
    let mut offset = 0_u64;
    loop {
        let read = match live.read_at(&mut buffer, offset) {
            Ok(read) => read,
            Err(cause) if cause.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(cause) => return Err(cause),
        };
        if read == 0 {
            break;
        }
        std::io::Write::write_all(&mut kept, &buffer[..read])?;
        offset += read as u64;
    }
    kept.sync_all()
}

/// Removes the restore record and syncs its folder. Input: the root. Output: Ok once gone.
fn clear(root: &Path) -> Result<(), StorageError> {
    std::fs::remove_file(root.join(RESTORE_RECORD_FILE)).map_err(restore_failed)?;
    std::fs::File::open(root)
        .and_then(|folder| folder.sync_all())
        .map_err(restore_failed)
}

/// Carries on with the 2.5 data after a restore stopped before it changed anything: under the
/// restore lock, engine.db must pass its check again at a 2.5 version before the record is
/// removed. Input: the database path. Output: Ok once the record is gone, or the refusal.
pub fn continue_2_5(path: &Path) -> Result<(), StorageError> {
    let path = &real_database(path)?;
    continue_2_5_with(path, |_| {})
}

/// [`continue_2_5`] with a step run on the root before the lock; the record is read under the
/// lock. Inputs: the database path and the step. Output: as [`continue_2_5`].
pub(super) fn continue_2_5_with(path: &Path, before_lock: fn(&Path)) -> Result<(), StorageError> {
    let root = path
        .parent()
        .ok_or_else(|| restore_failed("the database has no folder"))?;
    before_lock(root);
    let (_lock, db) = held(path)?;
    let Some(Broken::Restoring(_)) = broken_record(root) else {
        return Err(check_failed("the record is not a restore that stopped"));
    };
    let found = intact(&db)?;
    if found <= V24_VERSION_MAX {
        return Err(check_failed("engine.db holds 2.4 data"));
    }
    clear(root)
}

/// Finishes a restore that wrote the 2.4 data and stopped before it recorded so: under the
/// restore lock, engine.db must pass its check at a 2.4 version, the engine's key sweep runs
/// again over the named copy, and the record becomes `restored <copy>`. Inputs: the database
/// path and the sweep. Output: the copy's name, or the refusal with the record as it was.
pub fn finish(
    path: &Path,
    after_restore: &dyn Fn(&Connection, &Path, &Path),
) -> Result<String, StorageError> {
    let path = &real_database(path)?;
    let root = path
        .parent()
        .ok_or_else(|| restore_failed("the database has no folder"))?;
    let (_lock, db) = held(path)?;
    let Some(Broken::Restoring(Some(name))) = broken_record(root) else {
        return Err(error(PUTBACK_COPY_MISSING));
    };
    if intact(&db)? > V24_VERSION_MAX {
        return Err(check_failed("engine.db holds 2.5 data"));
    }
    let folder = root.join(BACKUPS).join(&name);
    if !std::fs::symlink_metadata(&folder).is_ok_and(|found| found.is_dir()) {
        return Err(error(PUTBACK_COPY_MISSING));
    }
    after_restore(&db, root, &folder);
    write_restore_record(root, &format!("{RECORD_RESTORED} {name}"))?;
    Ok(name)
}
