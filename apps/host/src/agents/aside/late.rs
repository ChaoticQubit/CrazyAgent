use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::io::{ErrorKind, Read as _};
use std::path::Path;
use std::time::{Duration, Instant};

use kernel_storage::folder::Below;
use rustix::fs::{Access, AtFlags, FileType, Stat, accessat, statat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use super::super::now_ms;

/// The most entries of a folder that are looked at.
const LOOKED_AT_MAX: usize = 1 << 24;

/// The bytes of a file that are read at once.
const PIECE: usize = 1 << 16;

/// The moments, in milliseconds since the epoch, up to which what is in a folder was decided on. The
/// one of the folders in it is later where the host itself takes files out of them after the other.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub(in super::super) struct Since {
    pub(in super::super) files: u64,
    pub(in super::super) folders: u64,
}

impl Since {
    /// One moment for everything.
    pub(in super::super) fn moment(at: u64) -> Self {
        Self {
            files: at,
            folders: at,
        }
    }
}

/// One entry of a folder that is looked through.
struct Entry<'a> {
    /// The folder it is in and its name there.
    folder: &'a Below,
    name: &'a [u8],
    /// Its path below the top.
    path: &'a [u8],
    is_folder: bool,
    found: &'a Stat,
}

impl Entry<'_> {
    /// When it was last written, and when that or anything else of it changed.
    #[allow(clippy::unnecessary_cast)]
    fn times(&self) -> [(i64, i64); 2] {
        let of = self.found;
        [
            (of.st_mtime as i64, of.st_mtime_nsec as i64),
            (of.st_ctime as i64, of.st_ctime_nsec as i64),
        ]
    }

    /// The later of its times, in milliseconds since the epoch.
    fn changed_ms(&self) -> u64 {
        let [written, changed] = self.times();
        let (seconds, nanos) = written.max(changed);
        let millis = seconds.saturating_mul(1_000);
        u64::try_from(millis.saturating_add(nanos / 1_000_000)).unwrap_or_default()
    }

    /// The content of a file with more names than this one, in one number. Its other names may be moved
    /// without a change of what it holds, and that sets the time anything of it changed. Inputs: what
    /// makes the number and whether the time is over. Output: the number, or none for a file with one
    /// name, for one that cannot be read and where the time was over first.
    #[allow(clippy::unnecessary_cast)]
    fn content(&self, by: &RandomState, over: &dyn Fn() -> bool) -> Option<u64> {
        let kind = FileType::from_raw_mode(self.found.st_mode);
        if kind != FileType::RegularFile || self.found.st_nlink as u64 == 1 {
            return None;
        }
        let mut file = self.folder.file(self.name).ok()??;
        let mut hasher = by.build_hasher();
        let mut piece = vec![0; PIECE];
        loop {
            match file.read(&mut piece) {
                _ if over() => return None,
                Ok(0) => return Some(hasher.finish()),
                Ok(count) => hasher.write(&piece[..count]),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
    }

    /// Whether it was last changed by its own move or its rights, which leave the time its content
    /// changed as it was, and not by what was put in or taken out, which sets both.
    fn moved(&self) -> bool {
        let [written, changed] = self.times();
        written != changed
    }
}

/// Whether what is in a folder that cannot be opened to be read could be changed all the same: one can
/// go into it, as by the name of a file. Inputs: the folder it is in and its path there.
fn is_enterable(folder: &Below, path: &[u8]) -> bool {
    let may = accessat(folder, path, Access::EXEC_OK, AtFlags::EACCESS);
    !matches!(may, Err(Errno::ACCESS | Errno::PERM | Errno::NOENT))
}

/// The most folders a look holds open, one in the other. What lies below them is opened again from
/// the top once they are closed.
const HELD_MAX: usize = 64;

/// A look through a folder that ends at the first entry which is not taken.
struct Look<'a> {
    over: &'a dyn Fn() -> bool,
    /// Whether an entry does not count, asked with its path and whether it is a folder, into which
    /// the look then does not go.
    left_out: &'a dyn Fn(&[u8], bool) -> bool,
    takes: &'a mut dyn FnMut(&Entry<'_>) -> bool,
    /// Whether a folder is passed over that cannot be read and in which files can be changed.
    enterable: bool,
    left: usize,
}

impl Look<'_> {
    /// Looks at what one folder holds. Inputs: the folder, open, and its path below the top.
    /// Output: the folders in it, or none where an entry is not taken or cannot be told.
    fn through(&mut self, folder: &Below, path: &[u8]) -> Option<Vec<Vec<u8>>> {
        let names = match folder.names_up_to(b"", self.left.saturating_add(1)) {
            Err(error) if denied(&error) => {
                return self.passes(folder, b".").then(Vec::new);
            }
            Ok(names) if names.len() <= self.left => names,
            _ => return None,
        };
        self.left -= names.len();
        let mut folders = Vec::new();
        for (name, _) in names {
            if (self.over)() {
                return None;
            }
            let found = match statat(folder, &name[..], AtFlags::SYMLINK_NOFOLLOW) {
                Err(Errno::ACCESS | Errno::PERM | Errno::NOENT) => continue,
                found => found.ok()?,
            };
            let is_folder = FileType::from_raw_mode(found.st_mode) == FileType::Directory;
            let path = joined(path, &name);
            if (self.left_out)(&path, is_folder) {
                continue;
            }
            let entry = Entry {
                folder,
                name: &name,
                path: &path,
                is_folder,
                found: &found,
            };
            if !(self.takes)(&entry) {
                return None;
            }
            if is_folder {
                folders.push(name);
            }
        }
        Some(folders)
    }

    /// Whether a folder that cannot be read is passed over. Inputs: as [`is_enterable`] takes them.
    fn passes(&self, folder: &Below, path: &[u8]) -> bool {
        self.enterable || !is_enterable(folder, path)
    }

    /// Looks at everything in a folder. Output: whether all of it was looked at and taken.
    fn all(&mut self, top: &Path) -> bool {
        let Ok(copy) = Below::open(top) else {
            return false;
        };
        let mut later = vec![Vec::new()];
        while let Some(path) = later.pop() {
            let mut next = match copy.below(&path) {
                Ok(found) => found.map(|folder| (folder, path)),
                Err(error) if denied(&error) && self.passes(&copy, &path) => None,
                Err(_) => return false,
            };
            let mut held: Vec<(Below, Vec<u8>, Vec<Vec<u8>>)> = Vec::new();
            loop {
                if let Some((folder, path)) = next.take() {
                    let Some(folders) = self.through(&folder, &path) else {
                        return false;
                    };
                    held.push((folder, path, folders));
                }
                let depth = held.len();
                let Some((folder, path, folders)) = held.last_mut() else {
                    break;
                };
                let Some(name) = folders.pop() else {
                    held.pop();
                    continue;
                };
                let below = joined(path, &name);
                if depth == HELD_MAX {
                    later.push(below);
                    continue;
                }
                next = match folder.below(&name) {
                    Ok(found) => found.map(|folder| (folder, below)),
                    Err(error) if denied(&error) && self.passes(folder, &name) => None,
                    Err(_) => return false,
                };
            }
        }
        true
    }
}

fn denied(error: &std::io::Error) -> bool {
    error.kind() == ErrorKind::PermissionDenied
}

/// The path of an entry of the folder at `path`, which is empty for the top.
fn joined(path: &[u8], name: &[u8]) -> Vec<u8> {
    match path.is_empty() {
        true => name.to_vec(),
        false => [path, b"/", name].concat(),
    }
}

/// Whether something was written, made or moved into a folder after what is in it was decided on, yes
/// where that cannot be told: also with the clock now before those moments, when the look is not over
/// in time, and with a folder in it that cannot be read and in which files can be changed. One nobody
/// can go into says nothing, and neither does the folder's own time. What was put into a folder or
/// taken out between the two moments is taken for the host's own work, also in one moved in then,
/// since a name taken out sets the times a move leaves apart. What counts must be held against its
/// names as well ([`Note`]). Inputs: the folder, the moments and the longest the look takes.
pub(super) fn written(top: &Path, since: Since, within: Duration) -> bool {
    if now_ms() < since.files.max(since.folders) {
        return true;
    }
    let until = Instant::now() + within;
    let mut look = Look {
        over: &|| Instant::now() >= until,
        left_out: &|_, _| false,
        takes: &mut |entry| {
            let at = entry.changed_ms();
            match entry.is_folder {
                true => at <= since.folders && (at <= since.files || !entry.moved()),
                false => at <= since.files,
            }
        },
        enterable: false,
        left: LOOKED_AT_MAX,
    };
    !look.all(top)
}

/// What a folder held at one moment, in one number: the path of each folder and file in it, and of a
/// file what tells it from itself after any change, its times down to the nanosecond, its size and its
/// number on the disk. Of a file with several names its content and rights stand for the time anything
/// of it changed, which a move of another name sets too. No time is held against a clock, so one that lies ahead tells no less.
pub(in super::super) struct Note {
    sum: u64,
    by: RandomState,
}

impl Note {
    /// Notes what a folder holds. Inputs: the folder, whether the time is over and whether something
    /// does not count, asked with its path below the folder and whether it is a folder, into which the
    /// look then does not go. Output: the note, none when not all of it could be looked at in time.
    pub(in super::super) fn of(
        top: &Path,
        over: &dyn Fn() -> bool,
        left_out: &dyn Fn(&[u8], bool) -> bool,
    ) -> Option<Self> {
        let by = RandomState::new();
        let sum = summed(&by, top, over, left_out, &|_, _| None)?;
        Some(Self { sum, by })
    }

    /// Whether a folder still holds just what was noted. Inputs: as [`Note::of`] takes them, and
    /// whether something the note does not hold may be there all the same, none for what the note
    /// speaks for. Output: no also when not all of it could be looked at in time.
    pub(in super::super) fn holds(
        &self,
        top: &Path,
        over: &dyn Fn() -> bool,
        left_out: &dyn Fn(&[u8], bool) -> bool,
        beside: &dyn Fn(&[u8], bool) -> Option<bool>,
    ) -> bool {
        summed(&self.by, top, over, left_out, beside) == Some(self.sum)
    }
}

/// The number of what a folder holds, none where something may not be there or it cannot be told.
/// Inputs: what makes the numbers, and the rest as [`Note::holds`] takes it.
fn summed(
    by: &RandomState,
    top: &Path,
    over: &dyn Fn() -> bool,
    left_out: &dyn Fn(&[u8], bool) -> bool,
    beside: &dyn Fn(&[u8], bool) -> Option<bool>,
) -> Option<u64> {
    let mut sum = 0_u64;
    let mut look = Look {
        over,
        left_out,
        takes: &mut |entry| {
            if let Some(may) = beside(entry.path, entry.is_folder) {
                return may;
            }
            let of = entry.found;
            let file = (!entry.is_folder).then(|| {
                let [written, changed] = entry.times();
                let content = entry.content(by, over).map(|content| (content, of.st_mode));
                let changed = content.ok_or(changed);
                (of.st_ino, of.st_size, written, changed)
            });
            sum = sum.wrapping_add(by.hash_one((entry.path, file)));
            true
        },
        enterable: true,
        left: LOOKED_AT_MAX,
    };
    look.all(top).then_some(sum)
}
