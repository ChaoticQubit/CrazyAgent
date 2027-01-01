use super::private::{self, Call};
use super::{BoundaryError, container};
use crate::back::Reach;
use crate::grants::{self, RECORD_BYTES_MAX};
use crate::plan::{same, within};
use crate::profile::check_container;
use crate::wait::Wait;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF, FILE_SYNCHRONOUS_IO_NONALERT,
};
use windows_sys::Win32::Foundation::{STATUS_DELETE_PENDING, STATUS_SHARING_VIOLATION};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

/// The most records one look at the grants folder goes through.
pub(super) const RECORDS_MAX: usize = 4096;

/// The records in a listing of the grants folder, at most [`RECORDS_MAX`] of them, however many other
/// files lie between.
pub(super) fn records(listing: fs::ReadDir) -> impl Iterator<Item = fs::DirEntry> {
    let record = |item: &fs::DirEntry| recorded(&item.file_name()).is_some();
    listing.flatten().filter(record).take(RECORDS_MAX)
}

/// The container a record's file name carries, none for another file.
pub(super) fn recorded(name: &OsStr) -> Option<&str> {
    let name = name.to_str()?.strip_prefix("container-")?;
    let name = name.strip_suffix(".grants")?;
    check_container(name).is_ok().then_some(name)
}

/// The file that a helper which runs a container's agent keeps open. It is there from before a start
/// gives the agent anything until a release begins to take it back. Inputs: the grants folder and the
/// container.
pub(super) fn mark_of(folder: &Path, container: &str) -> PathBuf {
    folder.join(format!("container-{container}.runs"))
}

/// A container whose access is being taken back: no helper runs its agent, and none will before its
/// next start gives it its entries again.
struct Leaving {
    sid: Vec<u8>,
    wrote: Vec<String>,
}

/// What the other containers' records say: the guarded paths they name, none of which is told when one
/// of them, or the folder, cannot be read, so a release never brings back an original list another
/// container may still rely on; and the containers whose access is being taken back.
pub(super) struct Others {
    guarded: Option<Vec<String>>,
    leaving: Vec<Leaving>,
}

impl Others {
    /// Reads every other container's record in the grants folder; one removed meanwhile was released
    /// and guards nothing. Inputs: the grants folder and this container's record.
    pub(super) fn read(folder: &Path, own: &Path) -> Self {
        let mut others = Self {
            guarded: None,
            leaving: Vec::new(),
        };
        let Ok(listing) = fs::read_dir(folder) else {
            return others;
        };
        let mut paths = Vec::new();
        let (mut read, mut whole) = (0, true);
        for item in listing {
            let Ok(item) = item else {
                whole = false;
                break;
            };
            let path = item.path();
            let name = item.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with("container-") || !name.ends_with(".grants") || path == own {
                continue;
            }
            if read == RECORDS_MAX {
                whole = false;
                break;
            }
            read += 1;
            match others.add(folder, &path) {
                Some(guarded) => paths.extend(guarded),
                None => whole = false,
            }
        }
        assert!(paths.len() <= RECORDS_MAX * grants::ENTRIES_MAX);
        others.guarded = whole.then_some(paths);
        others
    }

    /// Reads one record. Output: the paths it guards, or none when it cannot be read.
    fn add(&mut self, folder: &Path, path: &Path) -> Option<Vec<String>> {
        let Some(file) = there(path).ok()? else {
            return Some(Vec::new());
        };
        let name = recorded(path.file_name()?)?.to_owned();
        let entries = grants::decode(&text(file, RECORD_BYTES_MAX).ok()?).ok()?;
        let sid = container::sid(&name).ok()?.bytes();
        let of = |wanted: fn(&crate::plan::Ace) -> bool| {
            let entries = entries.iter().filter(move |entry| wanted(entry));
            entries.map(|entry| entry.path.clone()).collect::<Vec<_>>()
        };
        let mark = fs::symlink_metadata(mark_of(folder, &name));
        if mark.is_err_and(|error| error.kind() == ErrorKind::NotFound) {
            self.leaving.push(Leaving {
                sid,
                wrote: of(|entry| entry.access.writes_below()),
            });
        }
        Some(of(|entry| entry.access.cuts()))
    }

    /// Whether another container still guards `path`.
    pub(super) fn guard(&self, path: &str) -> bool {
        let guards = |paths: &Vec<String>| paths.iter().any(|guarded| same(guarded, path));
        self.guarded.as_ref().is_none_or(guards)
    }

    /// What the containers leave at a path whose access is being taken back. Input: the path.
    pub(super) fn leaving<'a>(&'a self, path: &str) -> Vec<Reach<'a>> {
        let leaving = self.leaving.iter().map(|leaving| Reach {
            container: &leaving.sid,
            wrote: leaving.wrote.iter().any(|root| within(path, root)),
            own: false,
        });
        leaving.collect()
    }

    /// What is taken off the saved list of a path: first what the container being taken off leaves there, and
    /// then what those leave whose access is being taken back beside it. Inputs: the path, that container's
    /// SID and whether its agent could write there.
    pub(super) fn reaches<'a>(&'a self, path: &str, sid: &'a [u8], wrote: bool) -> Vec<Reach<'a>> {
        let own = Reach {
            container: sid,
            wrote,
            own: false,
        };
        std::iter::once(own).chain(self.leaving(path)).collect()
    }
}

/// Opens the lock file with no sharing, which only one launch can hold at a time, and asks again
/// while another launch holds it or deletes it at its end. Inputs: the lock file, the refusal when it
/// stays busy and how long to wait. Output: the held lock, or the refusal.
pub(super) fn lock(path: &Path, busy: &'static str, wait: &Wait) -> Result<File, BoundaryError> {
    let held = wait.answer(|| alone(path, FILE_OPEN_IF));
    let held = held.map_err(|_| BoundaryError::Refused("the grants folder cannot be written"))?;
    held.ok_or(BoundaryError::Refused(busy))
}

/// Whether a helper keeps its mark open. Inputs: the mark and how long to give one that ends right now.
pub(super) fn marked(mark: &Path, ends: &Wait) -> bool {
    match ends.answer(|| alone(mark, FILE_OPEN)) {
        Ok(opened) => opened.is_none(),
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}

/// Opens a file of the grants folder that nobody else has open. Inputs: its path and whether it is made
/// when it is missing. Output: the handle, none while another program has it open or its deletion is
/// not over, or the error.
fn alone(path: &Path, disposition: u32) -> io::Result<Option<File>> {
    let (folder, name) = beside(path)?;
    let call = Call {
        access: FILE_GENERIC_READ | FILE_GENERIC_WRITE,
        share: 0,
        disposition,
        options: FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
    };
    match private::nt_asked(&folder, &name, &call, None) {
        Ok(opened) => Ok(Some(opened)),
        Err(STATUS_SHARING_VIOLATION | STATUS_DELETE_PENDING) => Ok(None),
        Err(status) => Err(private::told(status)),
    }
}

/// Opens a record to read it. Output: the handle, none for one that is gone or is being deleted, or the
/// error.
fn there(path: &Path) -> io::Result<Option<File>> {
    let (folder, name) = beside(path)?;
    let call = Call {
        access: FILE_GENERIC_READ,
        share: FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        disposition: FILE_OPEN,
        options: FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
    };
    private::nt_open_if_there(&folder, &name, &call)
}

/// The folder a file is in, opened, and the file's checked name.
fn beside(path: &Path) -> io::Result<(File, Vec<u16>)> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(ErrorKind::InvalidInput.into());
    };
    let folder = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)?;
    Ok((folder, private::segment(name)?))
}

/// Reads a record's text, at most one byte past its size limit so a longer one is refused
/// when decoded. Inputs: the open file and the limit. Output: the text, or the read error.
pub(super) fn text(file: File, max: usize) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut bytes)?;
    assert!(bytes.len() <= max + 1);
    String::from_utf8(bytes).map_err(|error| std::io::Error::new(ErrorKind::InvalidData, error))
}

/// Replaces a record with `text` in one step: written beside it under the `staging`
/// extension, flushed to disk, then renamed over it, so a crash leaves the old record or the
/// new one, never a mix. Inputs: the record, the staging extension and the text. Output:
/// whether it was written.
pub(super) fn replace(path: &Path, staging: &str, text: &str) -> bool {
    let staging = path.with_extension(staging);
    assert_ne!(staging, path);
    let written = File::create(&staging)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&staging, path));
    if written.is_err() {
        let _ = fs::remove_file(&staging);
    }
    written.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };

    const LONG: Duration = Duration::from_secs(60);

    /// A lock file whose deletion waits for its last handle, as at the end of a release beside a start.
    fn going(path: &Path) -> File {
        use std::os::windows::io::AsRawHandle;
        let file = OpenOptions::new()
            .access_mode(FILE_GENERIC_READ | DELETE)
            .open(path)
            .unwrap();
        let delete = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the handle is open, and the call reads one whole record that outlives it.
        let marked = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                std::ptr::from_ref(&delete).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        assert_ne!(marked, 0, "{}", io::Error::last_os_error());
        file
    }

    #[test]
    fn a_lock_that_is_being_deleted_is_waited_for_and_made_again() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("container-crazyagent.test.lock");
        fs::write(&path, "").unwrap();
        let held = going(&path);
        let plain = fs::File::open(&path).unwrap_err();
        assert_eq!(plain.kind(), ErrorKind::PermissionDenied, "{plain}");
        let busy = lock(&path, "busy", &Wait::lasting(Duration::ZERO));
        assert!(
            matches!(busy, Err(BoundaryError::Refused("busy"))),
            "{busy:?}"
        );
        drop(held);
        let _lock = lock(&path, "busy", &Wait::lasting(LONG)).unwrap();
        assert!(path.exists());
    }

    #[test]
    fn a_folder_nobody_may_write_in_is_refused_at_once() {
        let folder = tempfile::tempdir().unwrap();
        let begun = std::time::Instant::now();
        let path = folder.path().join("missing").join("x.lock");
        let refused = lock(&path, "busy", &Wait::lasting(LONG));
        assert!(
            matches!(refused, Err(BoundaryError::Refused(why)) if why != "busy"),
            "{refused:?}"
        );
        assert!(begun.elapsed() < LONG);
    }

    #[test]
    fn a_mark_that_is_not_there_says_nobody_runs_and_is_not_made() {
        let folder = tempfile::tempdir().unwrap();
        let mark = mark_of(folder.path(), "crazyagent.test");
        let now = Wait::lasting(Duration::ZERO);
        assert!(!marked(&mark, &now));
        assert!(!mark.exists());
        fs::write(&mark, "").unwrap();
        let held = File::open(&mark).unwrap();
        assert!(marked(&mark, &now));
        drop(held);
        assert!(!marked(&mark, &now));
    }

    #[test]
    fn a_record_that_is_being_deleted_guards_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("container-crazyagent.test.grants");
        let guarded = crate::plan::Ace {
            path: r"C:\work\keys".into(),
            access: crate::plan::Access::Hidden,
        };
        fs::write(&path, grants::encode(&[guarded]).unwrap()).unwrap();
        let read = || Others::read(folder.path(), Path::new("own")).guard(r"C:\work\keys");
        assert!(read());
        let held = going(&path);
        assert!(!read());
        drop(held);
        assert!(!read());
    }
}
