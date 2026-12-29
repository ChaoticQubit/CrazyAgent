use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString};
use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat};

#[cfg(test)]
mod tests;

/// The folder of an agent's home that Claude Code keeps its transcripts in.
const TOP: &CStr = c"projects";
/// The deepest folder looked in, the most entries examined in one look and the most
/// transcripts followed, the last changed first.
const DEPTH_MAX: usize = 6;
const ENTRIES_MAX: usize = 8192;
const FILES_MAX: usize = 256;
/// The most bytes of one transcript held at once. A longer line is left out.
const WINDOW_BYTES: usize = 2 << 20;
/// The most bytes followed of one transcript.
const FILE_BYTES_MAX: u64 = 512 << 20;

const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const PLAIN: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

/// How far one transcript has been read.
#[derive(Default)]
struct Cursor {
    identity: (u64, u64),
    offset: u64,
    /// The size up to which nothing more can be taken.
    settled: u64,
    /// Whether the rest of an overlong line is being passed over.
    skipping: bool,
}

struct Found {
    changed: (i64, i64),
    path: Vec<CString>,
    identity: (u64, u64),
    size: u64,
}

/// The new whole lines of one look, and whether the byte budget cut it short.
pub(super) struct Look {
    pub lines: Vec<u8>,
    pub more: bool,
}

/// Follows the transcripts under an agent's home. The agent writes them, so no link of any
/// kind is followed and only its plain files are opened.
pub(super) struct Transcripts {
    home: PathBuf,
    cursors: BTreeMap<Vec<CString>, Cursor>,
}

fn plain(stat: &Stat) -> bool {
    FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
        && stat.st_nlink == 1
        && stat.st_uid == rustix::process::geteuid().as_raw()
}

fn identity(stat: &Stat) -> (u64, u64) {
    (stat.st_dev as _, stat.st_ino)
}

fn list(folder: &OwnedFd, path: &mut Vec<CString>, examined: &mut usize, found: &mut Vec<Found>) {
    let Ok(entries) = Dir::read_from(folder) else {
        return;
    };
    let others = entries
        .flatten()
        .filter(|entry| ![c".", c".."].contains(&entry.file_name()));
    for entry in others {
        if *examined >= ENTRIES_MAX {
            return;
        }
        *examined += 1;
        look_at(folder, entry.file_name(), path, examined, found);
    }
}

/// Keeps one entry if it is a transcript and lists it if it is a folder within the depth.
fn look_at(
    folder: &OwnedFd,
    name: &CStr,
    path: &mut Vec<CString>,
    examined: &mut usize,
    found: &mut Vec<Found>,
) {
    let Ok(stat) = rustix::fs::statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) else {
        return;
    };
    path.push(name.to_owned());
    if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
        let below = (path.len() < DEPTH_MAX)
            .then(|| rustix::fs::openat(folder, name, FOLDER, Mode::empty()).ok())
            .flatten();
        if let Some(below) = below {
            list(&below, path, examined, found);
        }
    } else if plain(&stat) && name.to_bytes().ends_with(b".jsonl") {
        found.push(Found {
            identity: identity(&stat),
            size: u64::try_from(stat.st_size).unwrap_or(0),
            changed: (stat.st_mtime, stat.st_mtime_nsec as _),
            path: path.clone(),
        });
    }
    path.pop();
}

impl Cursor {
    /// Takes the whole lines after what was read, a window at a time, until the budget is
    /// used. Output: whether the budget cut it short.
    fn take(
        &mut self,
        file: &File,
        size: u64,
        budget: &mut usize,
        keep: fn(&[u8]) -> bool,
        lines: &mut Vec<u8>,
    ) -> bool {
        let size = size.min(FILE_BYTES_MAX);
        while self.offset < size {
            if *budget == 0 {
                return true;
            }
            let window = usize::try_from(size - self.offset)
                .map_or(WINDOW_BYTES, |left| left.min(WINDOW_BYTES));
            let mut bytes = vec![0; window];
            if file.read_exact_at(&mut bytes, self.offset).is_err() {
                return false;
            }
            *budget = budget.saturating_sub(window);
            let taken = if self.skipping {
                match bytes.iter().position(|byte| *byte == b'\n') {
                    Some(end) => {
                        self.skipping = false;
                        end + 1
                    }
                    None => window,
                }
            } else if let Some(end) = bytes.iter().rposition(|byte| *byte == b'\n') {
                for line in bytes[..=end].split_inclusive(|byte| *byte == b'\n') {
                    if keep(line) {
                        lines.extend_from_slice(line);
                    }
                }
                end + 1
            } else if window == WINDOW_BYTES {
                self.skipping = true;
                window
            } else {
                break;
            };
            self.offset += taken as u64;
        }
        self.settled = size;
        false
    }
}

impl Transcripts {
    pub(super) fn new(home: PathBuf) -> Self {
        Self {
            home,
            cursors: BTreeMap::new(),
        }
    }

    /// Reads what the transcripts gained. A transcript that did not change is only looked
    /// at, never opened. Inputs: the most bytes to read, about, and which lines to keep.
    pub(super) fn look(&mut self, mut budget: usize, keep: fn(&[u8]) -> bool) -> Look {
        let mut look = Look {
            lines: Vec::new(),
            more: false,
        };
        let Ok(home) = rustix::fs::open(&self.home, FOLDER, Mode::empty()) else {
            return look;
        };
        let Ok(top) = rustix::fs::openat(&home, TOP, FOLDER, Mode::empty()) else {
            return look;
        };
        let mut found = Vec::new();
        list(&top, &mut Vec::new(), &mut 0, &mut found);
        found.sort_by_key(|file| std::cmp::Reverse(file.changed));
        found.truncate(FILES_MAX);
        let listed: BTreeSet<&[CString]> = found.iter().map(|file| file.path.as_slice()).collect();
        self.cursors
            .retain(|path, _| listed.contains(path.as_slice()));
        for file in found {
            let cursor = self.cursors.entry(file.path.clone()).or_default();
            if cursor.identity != file.identity || file.size < cursor.offset {
                *cursor = Cursor {
                    identity: file.identity,
                    ..Cursor::default()
                };
            }
            if cursor.settled == file.size.min(FILE_BYTES_MAX) {
                continue;
            }
            let Some(opened) = open(&top, &file.path) else {
                continue;
            };
            look.more |= cursor.take(&opened, file.size, &mut budget, keep, &mut look.lines);
        }
        look
    }
}

/// Opens a listed file one folder at a time, so no part of its path can be a link.
fn open(top: &OwnedFd, path: &[CString]) -> Option<File> {
    let (name, folders) = path.split_last()?;
    let mut folder = None;
    for part in folders {
        let at = folder.as_ref().unwrap_or(top);
        folder = Some(rustix::fs::openat(at, part, FOLDER, Mode::empty()).ok()?);
    }
    let at = folder.as_ref().unwrap_or(top);
    let file = rustix::fs::openat(at, name, PLAIN, Mode::empty()).ok()?;
    plain(&rustix::fs::fstat(&file).ok()?).then(|| File::from(file))
}
