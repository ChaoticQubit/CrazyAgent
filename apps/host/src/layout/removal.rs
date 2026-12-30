use std::ffi::{CStr, CString};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, chmodat, fstat, renameat, statat};
use rustix::io::{Errno, Result};

use super::opened_to_owner;

#[cfg(test)]
mod tests;

/// The names handled before the walk lets others have the disk and the processor for [`PAUSE`].
const SLICE_NAMES: u64 = 1024;
const PAUSE: Duration = Duration::from_millis(5);
/// The pauses the walk waits for a host that has no file left to open.
const SHORT_PAUSES: usize = 2000;

/// Removes one name of an open folder with all it holds, however deep, with three folders open
/// at most. Every folder found is moved up to the top one and emptied there in its turn, so no
/// path is walked. No link is followed, this user's shut folders are opened, and what lies on
/// another disk than the open folder stays, unopened. The walk rests between slices of
/// [`SLICE_NAMES`]. Inputs: the open folder and a plain name. Output: done once nothing has the
/// name, or the last refusal, with all that could be removed gone.
pub(super) fn remove_tree(parent: BorrowedFd<'_>, name: &CStr) -> Result<()> {
    let plain = name.to_bytes();
    assert!(
        !matches!(plain, b"" | b"." | b"..") && !plain.contains(&b'/'),
        "one plain entry name"
    );
    let disk = fstat(parent)?.st_dev;
    let found = match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => return Ok(()),
        found => found?,
    };
    if FileType::from_raw_mode(found.st_mode) != FileType::Directory {
        return gone(parent, name, AtFlags::empty());
    }
    if found.st_dev != disk {
        return Err(Errno::XDEV);
    }
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let nanos = since.map_or(0, |since| since.as_nanos());
    let mut walk = Walk {
        top: opened(parent, name, disk)?,
        disk,
        prefix: format!(".emptying-{nanos}-"),
        moved: 0,
        handled: 0,
        removed: 0,
    };
    let mut emptied = 0;
    loop {
        let before = walk.removed;
        let mut refused = walk.pass(None)?;
        while emptied < walk.moved {
            let folder = walk.numbered(emptied);
            emptied += 1;
            refused = walk.clear(&folder).err().or(refused);
        }
        match gone(parent, name, AtFlags::REMOVEDIR) {
            Err(Errno::NOTEMPTY | Errno::EXIST) if walk.removed > before => {}
            Err(left) => return Err(refused.unwrap_or(left)),
            Ok(()) => return Ok(()),
        }
    }
}

/// One removal: its open top folder, the disk it stays on and the folders moved up to the top,
/// each named by [`Walk::numbered`] and its place in the count.
struct Walk {
    top: OwnedFd,
    disk: rustix::fs::Dev,
    prefix: String,
    moved: u64,
    handled: u64,
    removed: u64,
}

impl Walk {
    fn numbered(&self, place: u64) -> CString {
        CString::new(format!("{}{place}", self.prefix)).expect("a name of digits")
    }

    /// Empties and removes one folder that was moved up. Input: its name in the top folder.
    fn clear(&mut self, name: &CStr) -> Result<()> {
        let folder = opened(self.top.as_fd(), name, self.disk)?;
        loop {
            let before = self.removed;
            let refused = self.pass(Some(&folder))?;
            match gone(self.top.as_fd(), name, AtFlags::REMOVEDIR) {
                Err(Errno::NOTEMPTY | Errno::EXIST) if self.removed > before => {}
                Err(left) => return Err(refused.unwrap_or(left)),
                Ok(()) => return Ok(()),
            }
        }
    }

    /// Goes once through the names of a folder, which may miss some that move while it reads.
    /// Input: the folder, none for the top one, whose moved folders it passes over. Output: the
    /// last refusal of a name, if any, or why the folder cannot be read.
    fn pass(&mut self, folder: Option<&OwnedFd>) -> Result<Option<Errno>> {
        let mut refused = None;
        let listed = folder.unwrap_or(&self.top);
        for entry in with_a_file_free(|| Dir::read_from(listed))? {
            let entry = entry?;
            let name = entry.file_name();
            let own = folder.is_none() && name.to_bytes().starts_with(self.prefix.as_bytes());
            if own || matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            self.handled += 1;
            if self.handled.is_multiple_of(SLICE_NAMES) {
                std::thread::sleep(PAUSE);
            }
            match self.taken_out(folder, name) {
                Ok(()) => self.removed += 1,
                Err(error) => refused = Some(error),
            }
        }
        Ok(refused)
    }

    /// Takes one name out of a folder: a folder moves up to the top one, anything else is
    /// removed. macOS moves no folder that is shut against its owner, so that is opened first.
    fn taken_out(&mut self, folder: Option<&OwnedFd>, name: &CStr) -> Result<()> {
        let folder = folder.unwrap_or(&self.top).as_fd();
        let found = match statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => return Ok(()),
            found => found?,
        };
        if FileType::from_raw_mode(found.st_mode) != FileType::Directory {
            return gone(folder, name, AtFlags::empty());
        }
        if found.st_dev != self.disk {
            return Err(Errno::XDEV);
        }
        let own = found.st_uid == rustix::process::geteuid().as_raw();
        if own && u32::from(found.st_mode) & 0o700 != 0o700 {
            chmodat(folder, name, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)?;
        }
        renameat(folder, name, &self.top, self.numbered(self.moved))?;
        self.moved += 1;
        Ok(())
    }
}

/// Opens a folder as itself, never through a link, and refuses one on another disk.
fn opened(parent: BorrowedFd<'_>, name: &CStr, disk: rustix::fs::Dev) -> Result<OwnedFd> {
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY;
    let folder = with_a_file_free(|| opened_to_owner(parent, name, flags))?;
    match fstat(&folder)?.st_dev == disk {
        true => Ok(folder),
        false => Err(Errno::XDEV),
    }
}

/// Opens something again, up to [`SHORT_PAUSES`] times, while the host has no file left to open.
/// Input: what opens it. Output: what it gave last.
fn with_a_file_free<T>(open: impl Fn() -> Result<T>) -> Result<T> {
    for _ in 0..SHORT_PAUSES {
        match open() {
            Err(Errno::MFILE | Errno::NFILE) => std::thread::sleep(PAUSE),
            opened => return opened,
        }
    }
    open()
}

/// Removes one name; a name already gone is removed.
fn gone(parent: BorrowedFd<'_>, name: &CStr, how: AtFlags) -> Result<()> {
    match rustix::fs::unlinkat(parent, name, how) {
        Err(Errno::NOENT) => Ok(()),
        removed => removed,
    }
}
