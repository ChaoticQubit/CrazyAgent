use std::collections::BTreeSet;
use std::ffi::{CStr, CString};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::fs::{AtFlags, Dev, Dir, FileType, Mode, OFlags, Stat};
#[cfg(target_os = "macos")]
use rustix::fs::{CWD, SeekFrom};
use rustix::fs::{fchmod, fstat, openat, renameat, statat};
use rustix::io::{Errno, Result};

use super::handle_path;

#[cfg(test)]
mod tests;

/// The names handled before the walk lets others have the disk and the processor for [`PAUSE`].
const SLICE_NAMES: u64 = 1024;
const PAUSE: Duration = Duration::from_millis(5);
/// The pauses the walk waits for a host that has no file left to open.
const SHORT_PAUSES: usize = 2000;
/// The times one folder is gone through while something new is found in it each time.
const ROUNDS_MAX: usize = 64;
/// The names one removal handles before it counts as refused.
const NAMES_MAX: u64 = 1 << 24;

/// A folder as itself, never through a link.
const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// Removes one name of an open folder with all it holds, however deep, with three folders open
/// at most. Every folder found is moved up to the top one and emptied there in its turn, so no
/// path is walked. No link is followed, and what this user shut or locked is opened up. What
/// lies on another disk than the open folder stays, unopened, and so does every folder on the
/// way to it, since a disk whose folder moved can no longer be ejected. The walk rests between
/// slices of [`SLICE_NAMES`] and gives up on a tree that something still writes to. Inputs: the
/// open folder and a plain name.
///
/// # Errors
///
/// The last refusal, with all that could be removed gone.
pub(super) fn remove_tree(parent: BorrowedFd<'_>, name: &CStr) -> Result<()> {
    remove_names(parent, name, NAMES_MAX)
}

/// [`remove_tree`] for a tree of at most `names_left` names.
fn remove_names(parent: BorrowedFd<'_>, name: &CStr, names_left: u64) -> Result<()> {
    let plain = name.to_bytes();
    assert!(
        !matches!(plain, b"" | b"." | b"..") && !plain.contains(&b'/'),
        "one plain entry name"
    );
    let found = match looked_at(parent, name) {
        Err(Errno::NOENT) => return Ok(()),
        found => found?,
    };
    if !is_folder(&found) {
        return insisted(parent, name, &found, || {
            gone(parent, name, AtFlags::empty())
        });
    }
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let nanos = since.map_or(0, |since| since.as_nanos());
    let top = opened(parent, name, &found)?;
    let at = handle_path(top.as_fd()).map_err(|_| Errno::IO)?;
    let mut walk = Walk {
        disk: found.st_dev,
        holding: holding_disks(&at)?,
        top,
        prefix: format!(".emptying-{nanos}-"),
        moved: 0,
        handled: 0,
        hidden: false,
        names_left,
        removed: 0,
    };
    let mut emptied = 0;
    for _ in 0..ROUNDS_MAX {
        let before = walk.removed;
        let mut refused = walk.pass(None)?;
        while emptied < walk.moved {
            let folder = walk.numbered(emptied);
            emptied += 1;
            refused = walk.clear(&folder).err().or(refused);
        }
        at_moment("emptied");
        let removed = insisted(parent, name, &found, || {
            gone(parent, name, AtFlags::REMOVEDIR)
        });
        match removed {
            Err(Errno::NOTEMPTY | Errno::EXIST) if walk.removed > before && walk.names_left > 0 => {
            }
            Err(left) => return Err(refused.unwrap_or(left)),
            Ok(()) => return Ok(()),
        }
    }
    Err(Errno::BUSY)
}

/// Moves one name of an open folder to another folder of the same disk in one step, once a folder
/// this user shut or locked is opened up. Inputs: the folder and the name, and the folder it goes
/// to and its name there, which nothing has.
///
/// # Errors
///
/// Why everything is where it was: `BUSY` for a folder with a disk mounted in it.
pub(super) fn move_tree(
    parent: BorrowedFd<'_>,
    name: &CStr,
    into: BorrowedFd<'_>,
    to: &CStr,
) -> Result<()> {
    let found = looked_at(parent, name)?;
    if is_folder(&found) {
        let folder = opened(parent, name, &found)?;
        let at = handle_path(folder.as_fd()).map_err(|_| Errno::IO)?;
        if !disks_in(&at)?.is_empty() {
            return Err(Errno::BUSY);
        }
    }
    insisted(parent, name, &found, || renameat(parent, name, into, to))
}

/// One removal: its open top folder, the disk it stays on, the folders that lead to another
/// disk and the folders moved up to the top, each named by [`Walk::numbered`] and its place in
/// the count.
struct Walk {
    top: OwnedFd,
    disk: Dev,
    holding: BTreeSet<Id>,
    prefix: String,
    moved: u64,
    handled: u64,
    /// Whether a name was found since that nobody may look at.
    hidden: bool,
    names_left: u64,
    removed: u64,
}

impl Walk {
    fn numbered(&self, place: u64) -> CString {
        CString::new(format!("{}{place}", self.prefix)).expect("a name of digits")
    }

    /// Empties and removes one folder that was moved up, or removes what had taken its name by
    /// then. Input: its name in the top folder.
    fn clear(&mut self, name: &CStr) -> Result<()> {
        let found = statat(&self.top, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if !is_folder(&found) {
            return gone(self.top.as_fd(), name, AtFlags::empty());
        }
        let folder = opened(self.top.as_fd(), name, &found)?;
        for _ in 0..ROUNDS_MAX {
            let before = self.removed;
            let refused = self.pass(Some(&folder))?;
            let top = self.top.as_fd();
            let removed = insisted(top, name, &found, || gone(top, name, AtFlags::REMOVEDIR));
            match removed {
                Err(Errno::NOTEMPTY | Errno::EXIST) if self.removed > before => {}
                Err(left) => return Err(refused.unwrap_or(left)),
                Ok(()) => return Ok(()),
            }
        }
        Err(Errno::BUSY)
    }

    /// Goes once through the names of a folder, which may miss some that move while it reads. Those
    /// nobody may look at are opened up at the end, for the next time.
    /// Input: the folder, none for the top one, whose moved folders it passes over. Output: the
    /// last refusal of a name, if any, or why the folder cannot be read or no more names are
    /// handled.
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
            self.names_left = self.names_left.checked_sub(1).ok_or(Errno::BUSY)?;
            self.handled += 1;
            if self.handled.is_multiple_of(SLICE_NAMES) {
                std::thread::sleep(PAUSE);
            }
            match self.taken_out(folder, name) {
                Ok(()) => self.removed += 1,
                Err(error) => refused = Some(error),
            }
        }
        if std::mem::take(&mut self.hidden) {
            let folder = folder.unwrap_or(&self.top).as_fd();
            self.removed += shown(folder, None).unwrap_or(0);
        }
        Ok(refused)
    }

    /// Takes one name out of a folder: a folder moves up to the top one, anything else is
    /// removed. No system moves a folder that is shut against its owner, so that is opened first.
    fn taken_out(&mut self, folder: Option<&OwnedFd>, name: &CStr) -> Result<()> {
        let folder = folder.unwrap_or(&self.top).as_fd();
        let found = match statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
            Err(Errno::NOENT) => return Ok(()),
            found => found.inspect_err(|error| self.hidden |= *error == Errno::ACCESS)?,
        };
        at_moment("looked");
        let moves = is_folder(&found);
        if moves && (found.st_dev != self.disk || self.holding.contains(&id(&found))) {
            return Err(Errno::XDEV);
        }
        if moves && is_shut(&found) {
            opened(folder, name, &found)?;
        }
        let place = self.numbered(self.moved);
        let out = || match moves {
            true => renameat(folder, name, &self.top, &place),
            false => gone(folder, name, AtFlags::empty()),
        };
        match out() {
            Err(Errno::PERM | Errno::ACCESS) => {
                unlocked(folder, &fstat(folder)?)?;
                insisted(folder, name, &found, out)?;
            }
            done => done?,
        }
        self.moved += u64::from(moves);
        Ok(())
    }
}

/// What tells one entry of the disks from every other.
type Id = (Dev, u64);

#[allow(clippy::unnecessary_cast)]
fn id(found: &Stat) -> Id {
    (found.st_dev, found.st_ino as u64)
}

fn is_folder(found: &Stat) -> bool {
    FileType::from_raw_mode(found.st_mode) == FileType::Directory
}

fn is_own(found: &Stat) -> bool {
    found.st_uid == rustix::process::geteuid().as_raw()
}

/// Whether an entry is this user's and its mode shuts them out of it.
fn is_shut(found: &Stat) -> bool {
    is_own(found) && !Mode::from_raw_mode(found.st_mode).contains(Mode::RWXU)
}

/// Opens a folder of an open parent as itself, never through a link, and gives this user's own
/// folder its owner's rights back where they were taken away. Nothing but the folder that was
/// looked at is changed, whatever has its name by then. Inputs: the parent and the name.
///
/// # Errors
///
/// The system's, or `XDEV` for a folder on another disk than its parent.
pub(super) fn opened_to_owner(parent: BorrowedFd<'_>, name: &CStr) -> Result<OwnedFd> {
    opened(parent, name, &looked_at(parent, name)?)
}

/// What is at a name of an open folder, a link as itself, once an access list of this user's that
/// lets nobody look at it is off. Inputs: the folder and the name.
fn looked_at(parent: BorrowedFd<'_>, name: &CStr) -> Result<Stat> {
    match statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::ACCESS) if shown(parent, Some(name))? > 0 => {
            statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
        }
        found => found,
    }
}

/// [`opened_to_owner`] for a folder that was looked at. Inputs: the parent, the name and what was
/// found there. Output: the open folder, or the error, `STALE` for a name that has another entry.
fn opened(parent: BorrowedFd<'_>, name: &CStr, found: &Stat) -> Result<OwnedFd> {
    if !is_folder(found) {
        return Err(Errno::NOTDIR);
    }
    if found.st_dev != fstat(parent)?.st_dev {
        return Err(Errno::XDEV);
    }
    let open = || with_a_file_free(|| openat(parent, name, FOLDER, Mode::empty()));
    let folder = match open() {
        Err(Errno::ACCESS) if is_own(found) => {
            open_unopened(parent, name, found)?;
            open()?
        }
        opened => opened?,
    };
    let now = fstat(&folder)?;
    if id(&now) != id(found) {
        return Err(Errno::STALE);
    }
    let itself = || statat(&folder, c".", AtFlags::SYMLINK_NOFOLLOW);
    if is_own(&now) && (is_locked(&now) || itself().err() == Some(Errno::ACCESS)) {
        unlocked(folder.as_fd(), &now)?;
    }
    if is_shut(&now) {
        fchmod(&folder, Mode::RWXU)?;
    }
    Ok(folder)
}

/// The path that names an entry by its number on its disk, whatever its own names are by now.
#[cfg(target_os = "macos")]
fn by_number((disk, number): Id) -> CString {
    CString::new(format!("/.vol/{disk}/{number}")).expect("a path of digits")
}

/// Takes the lock, then the access list off an entry that nobody may open and, of a folder, gives
/// the owner every right. The entry is named by its number on its disk and not by the name it had,
/// so nothing but what was looked at is changed, and only as [`may_change`] allows. Input: what
/// was found.
#[cfg(target_os = "macos")]
fn open_unopened(_parent: BorrowedFd<'_>, _name: &CStr, found: &Stat) -> Result<()> {
    let place = by_number(id(found));
    let now = rustix::fs::lstat(&place)?;
    if id(&now) != id(found) {
        return Err(Errno::STALE);
    }
    if !may_change(now.st_uid, is_folder(&now), u64::from(now.st_nlink)) {
        return Err(Errno::PERM);
    }
    unlocked_by_number(&place, now.st_flags)?;
    if is_folder(&now) && is_shut(&now) {
        rustix::fs::chmodat(CWD, &place, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn unlocked_by_number(place: &CStr, flags: u32) -> Result<()> {
    if flags & LOCKS != 0 {
        crazyagent_macos_fs::set_flags_at(CWD, place, flags & !LOCKS).map_err(errno)?;
    }
    crazyagent_macos_fs::clear_acl_at(CWD, place).map_err(errno)
}

/// Takes the lock and the access list off the entries of an open folder that nobody may look at,
/// each as its folder tells of it, and only as [`may_change`] allows. Inputs: the folder, and the
/// one name to look for, none for all. Output: how many were opened up.
#[cfg(target_os = "macos")]
fn shown(folder: BorrowedFd<'_>, only: Option<&CStr>) -> Result<u64> {
    let disk = fstat(folder)?.st_dev;
    let mut opened = 0;
    rustix::fs::seek(folder, SeekFrom::Start(0))?;
    crazyagent_macos_fs::each_listed(folder, |entry| {
        let place = by_number((entry.disk, entry.number));
        let asked = entry.disk == disk && only.is_none_or(|name| name == entry.name);
        let names = entry.names.map_or(u64::MAX, u64::from);
        if asked
            && may_change(entry.owner, entry.is_folder, names)
            && rustix::fs::lstat(&place) == Err(Errno::ACCESS)
            && unlocked_by_number(&place, entry.flags).is_ok()
        {
            opened += 1;
        }
    })
    .map_err(errno)?;
    Ok(opened)
}

/// Only the owner of a folder decides who may look at what is in it.
#[cfg(not(target_os = "macos"))]
fn shown(_folder: BorrowedFd<'_>, _only: Option<&CStr>) -> Result<u64> {
    Ok(0)
}

/// Gives the owner every right to a folder nobody may open, through a handle that is that very
/// folder. Inputs: its parent, its name and what was found there.
#[cfg(not(target_os = "macos"))]
fn open_unopened(parent: BorrowedFd<'_>, name: &CStr, found: &Stat) -> Result<()> {
    use std::os::fd::AsRawFd as _;
    if !is_shut(found) {
        return Err(Errno::ACCESS);
    }
    let held = with_a_file_free(|| openat(parent, name, FOLDER | OFlags::PATH, Mode::empty()))?;
    if id(&fstat(&held)?) != id(found) {
        return Err(Errno::STALE);
    }
    rustix::fs::chmod(format!("/proc/self/fd/{}", held.as_raw_fd()), Mode::RWXU)
}

/// Does something with a name and, where that is refused, once more with the locks off what was
/// found there. Inputs: the open folder, the name, what was found and what to do.
fn insisted(
    folder: BorrowedFd<'_>,
    name: &CStr,
    found: &Stat,
    act: impl Fn() -> Result<()>,
) -> Result<()> {
    let refused = match act() {
        Err(refused @ (Errno::PERM | Errno::ACCESS)) => refused,
        done => return done,
    };
    unlocked_name(folder, name, found).map_err(|_| refused)?;
    act()
}

#[cfg(target_os = "macos")]
const LOCKS: u32 = 0x2 | 0x4;

/// Whether an entry is locked against a change or a removal by its owner.
#[cfg(target_os = "macos")]
fn is_locked(found: &Stat) -> bool {
    found.st_flags & LOCKS != 0
}

/// Whether an entry may be opened up: only this user's own folders and files of one name, since
/// another name of a file may be the owner's, elsewhere. Inputs: its user, whether it is a folder
/// and how many names it has.
#[cfg(target_os = "macos")]
fn may_change(user: u32, is_folder: bool, names: u64) -> bool {
    user == rustix::process::geteuid().as_raw() && (is_folder || names == 1)
}

#[cfg(target_os = "macos")]
fn errno(error: io::Error) -> Errno {
    Errno::from_io_error(&error).unwrap_or(Errno::IO)
}

/// Takes the locks and the access list off one open entry, as [`may_change`] allows. Inputs: the
/// entry and what it is.
#[cfg(target_os = "macos")]
fn unlocked(entry: BorrowedFd<'_>, now: &Stat) -> Result<()> {
    if !may_change(now.st_uid, is_folder(now), u64::from(now.st_nlink)) {
        return Err(Errno::PERM);
    }
    if is_locked(now) {
        crazyagent_macos_fs::set_flags(entry, now.st_flags & !LOCKS).map_err(errno)?;
    }
    crazyagent_macos_fs::clear_acl(entry).map_err(errno)
}

/// [`unlocked`] for the entry that was found at a name, a link as itself, and nothing else.
/// Inputs: the open folder, the name and what was found there.
#[cfg(target_os = "macos")]
fn unlocked_name(folder: BorrowedFd<'_>, name: &CStr, found: &Stat) -> Result<()> {
    let itself = OFlags::RDONLY | OFlags::SYMLINK | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let entry = match with_a_file_free(|| openat(folder, name, itself, Mode::empty())) {
        Err(Errno::ACCESS) => return open_unopened(folder, name, found),
        entry => entry?,
    };
    let now = fstat(&entry)?;
    if id(&now) != id(found) {
        return Err(Errno::STALE);
    }
    unlocked(entry.as_fd(), &now)
}

/// Only an administrator locks a file here.
#[cfg(not(target_os = "macos"))]
fn is_locked(_found: &Stat) -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
fn unlocked(_entry: BorrowedFd<'_>, _now: &Stat) -> Result<()> {
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn unlocked_name(_folder: BorrowedFd<'_>, _name: &CStr, _found: &Stat) -> Result<()> {
    Err(Errno::PERM)
}

/// The folders below a folder that lead to a disk mounted in it, none of them such a disk
/// itself. Input: the folder's path with no link in it.
fn holding_disks(folder: &Path) -> Result<BTreeSet<Id>> {
    let mut holding = BTreeSet::new();
    for disk in disks_in(folder)? {
        let above = disk.ancestors().skip(1);
        for at in above.take_while(|at| at.components().count() > folder.components().count()) {
            match rustix::fs::lstat(at) {
                Err(Errno::NOENT) => continue,
                found => holding.insert(id(&found?)),
            };
        }
    }
    Ok(holding)
}

/// Where disks are mounted below a folder, in any letter case. Input: the folder's path with no
/// link in it.
fn disks_in(folder: &Path) -> Result<Vec<PathBuf>> {
    let folder = folder.as_os_str().as_bytes();
    let mut disks = mount_points().map_err(|_| Errno::IO)?;
    disks.retain(|disk| {
        let disk = disk.as_os_str().as_bytes();
        disk.get(folder.len()) == Some(&b'/') && disk[..folder.len()].eq_ignore_ascii_case(folder)
    });
    Ok(disks)
}

/// Where every disk is mounted, those of the system's own data disk as its paths are written.
#[cfg(target_os = "macos")]
fn mount_points() -> io::Result<Vec<PathBuf>> {
    let shown = |disk: PathBuf| match disk.strip_prefix("/System/Volumes/Data") {
        Ok(below) if !below.as_os_str().is_empty() => Path::new("/").join(below),
        _ => disk,
    };
    Ok(crazyagent_macos_fs::mount_points()?
        .into_iter()
        .map(shown)
        .collect())
}

/// Where every disk is mounted, from the kernel's own list, which writes a blank, a line's end
/// and a backslash of a path as three octal digits.
#[cfg(not(target_os = "macos"))]
fn mount_points() -> io::Result<Vec<PathBuf>> {
    let listed = std::fs::read("/proc/self/mountinfo")?;
    let lines = listed.split(|byte| *byte == b'\n');
    let places = lines.filter_map(|line| line.split(|byte| *byte == b' ').nth(4));
    Ok(places.map(unescaped).collect())
}

#[cfg(any(test, not(target_os = "macos")))]
fn unescaped(written: &[u8]) -> PathBuf {
    let mut parts = written.split(|byte| *byte == b'\\');
    let mut path = parts.next().unwrap_or_default().to_vec();
    for part in parts {
        let (digits, rest) = part.split_at(part.len().min(3));
        let octal = digits.iter().try_fold(0_u32, |sum, digit| {
            matches!(digit, b'0'..=b'7').then(|| sum * 8 + u32::from(digit - b'0'))
        });
        path.extend(octal.and_then(|byte| u8::try_from(byte).ok()));
        path.extend(rest);
    }
    PathBuf::from(std::ffi::OsStr::from_bytes(&path))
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

#[cfg(not(test))]
fn at_moment(_moment: &str) {}

/// Runs what a row wants done at a moment of a removal on its thread.
#[cfg(test)]
fn at_moment(moment: &str) {
    tests::ACTING.with_borrow_mut(|act| {
        if let Some(act) = act {
            act(moment);
        }
    });
}
