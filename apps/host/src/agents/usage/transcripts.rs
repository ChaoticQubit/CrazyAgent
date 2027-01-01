use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::PathBuf;

use kernel_storage::folder::{self, Below, Kind};

#[cfg(test)]
mod tests;

/// The folder of an agent's home that Claude Code keeps its transcripts in.
const TOP: &[u8] = b"projects";
/// The deepest folder looked in, the most entries examined in one look and the most
/// transcripts followed, the last changed first.
const DEPTH_MAX: usize = 6;
const ENTRIES_MAX: usize = 8192;
const FILES_MAX: usize = 256;
/// The most bytes of one transcript held at once. A longer line is left out.
const WINDOW_BYTES: usize = 2 << 20;
/// The most bytes followed of one transcript.
const FILE_BYTES_MAX: u64 = 512 << 20;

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
    path: Vec<Vec<u8>>,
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
    cursors: BTreeMap<Vec<Vec<u8>>, Cursor>,
}

fn list(folder: &Below, path: &mut Vec<Vec<u8>>, examined: &mut usize, found: &mut Vec<Found>) {
    let left = ENTRIES_MAX.saturating_sub(*examined);
    for (name, _) in folder.entries_up_to(left).unwrap_or_default() {
        if *examined >= ENTRIES_MAX {
            return;
        }
        *examined += 1;
        look_at(folder, name, path, examined, found);
    }
}

/// Keeps one entry if it is a transcript and lists it if it is a folder within the depth.
fn look_at(
    folder: &Below,
    name: Vec<u8>,
    path: &mut Vec<Vec<u8>>,
    examined: &mut usize,
    found: &mut Vec<Found>,
) {
    let Ok(Some(about)) = folder.look(&name) else {
        return;
    };
    let is_transcript = about.is_own_file() && name.ends_with(b".jsonl");
    let below = (about.kind == Kind::Folder && path.len() + 1 < DEPTH_MAX)
        .then(|| folder.inside(&name).ok().flatten())
        .flatten();
    path.push(name);
    if let Some(below) = below {
        list(&below, path, examined, found);
    } else if is_transcript {
        found.push(Found {
            identity: (about.disk, about.number),
            size: about.size,
            changed: about.written,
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
        mut file: &File,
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
            let at = file.seek(SeekFrom::Start(self.offset));
            if at.and_then(|_| file.read_exact(&mut bytes)).is_err() {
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
        let Ok(Some(top)) = Below::open(&self.home).and_then(|home| home.inside(TOP)) else {
            return look;
        };
        let mut found = Vec::new();
        list(&top, &mut Vec::new(), &mut 0, &mut found);
        found.sort_by_key(|file| std::cmp::Reverse(file.changed));
        found.truncate(FILES_MAX);
        let listed: BTreeSet<&[Vec<u8>]> = found.iter().map(|file| file.path.as_slice()).collect();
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
fn open(top: &Below, path: &[Vec<u8>]) -> Option<File> {
    let (name, folders) = path.split_last()?;
    let mut folder = None;
    for part in folders {
        let at = folder.as_ref().unwrap_or(top);
        folder = Some(at.inside(part).ok()??);
    }
    let at = folder.as_ref().unwrap_or(top);
    let file = at.plain(name).ok()??;
    let about = folder::about(&file).ok()?;
    about.is_own_file().then_some(file)
}
