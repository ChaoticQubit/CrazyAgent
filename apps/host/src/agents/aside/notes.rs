use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use super::late::Since;

/// What is noted of a folder: its number on its disk and, where it is looked through before it is
/// deleted, the moments its content was decided on.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(from = "Written")]
struct Note {
    number: u64,
    since: Option<Since>,
}

/// A note as it is on disk. One of an earlier build is the number alone.
#[derive(Deserialize)]
#[serde(untagged)]
enum Written {
    Number(u64),
    Note { number: u64, since: Option<Since> },
}

impl From<Written> for Note {
    fn from(written: Written) -> Self {
        let (number, since) = match written {
            Written::Number(number) => (number, None),
            Written::Note { number, since } => (number, since),
        };
        Self { number, since }
    }
}

/// The file, in the folder of the agents' records, that says what the host set aside.
const FILE: &str = "set-aside.folders";

/// The folders the host set aside and has not deleted whole, each by its name and its number on
/// its disk. A folder under another name, or one that came to have such a name later, is not the
/// host's. The number stays when a project moves on its disk. On another disk it is a new one, so
/// what was set aside there is the owner's to remove.
pub(super) struct Notes {
    file: PathBuf,
    folders: Mutex<BTreeMap<String, Note>>,
}

fn name_of(folder: &Path) -> Option<&str> {
    folder.file_name().and_then(|name| name.to_str())
}

fn number_of(folder: &Path) -> io::Result<u64> {
    let found = fs::symlink_metadata(folder)?;
    match found.is_dir() {
        true => Ok(found.ino()),
        false => Err(ErrorKind::NotADirectory.into()),
    }
}

impl Notes {
    /// Reads what an earlier host noted. A file that cannot be read notes nothing, so no folder
    /// is deleted for it. Input: the folder of the agents' records.
    pub(super) fn read(records: &Path) -> Self {
        let file = records.join(FILE);
        let read = fs::read(&file).and_then(|bytes| Ok(serde_json::from_slice(&bytes)?));
        let folders = read.unwrap_or_else(|error| {
            if error.kind() != ErrorKind::NotFound {
                eprintln!("agents_set_aside_unreadable {error}");
            }
            BTreeMap::new()
        });
        Self {
            file,
            folders: Mutex::new(folders),
        }
    }

    fn held(&self) -> MutexGuard<'_, BTreeMap<String, Note>> {
        self.folders.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes a folder that is about to be set aside. Inputs: the folder, what makes a name of a
    /// time and since when it is looked through before it is deleted, if at all. Output: the name it
    /// is noted under, which no other has, or why it cannot be looked at. A note that cannot be
    /// written is only logged: this host deletes the folder all the same, and the next one leaves it
    /// to the owner.
    pub(super) fn add(
        &self,
        folder: &Path,
        named: impl Fn(u128) -> String,
        since: Option<Since>,
    ) -> io::Result<String> {
        let number = number_of(folder)?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let mut time = now.map_or(0, |now| now.as_nanos());
        let mut held = self.held();
        while held.contains_key(&named(time)) {
            time += 1;
        }
        let name = named(time);
        held.insert(name.clone(), Note { number, since });
        self.saved_or_told(&held);
        Ok(name)
    }

    fn noted(&self, folder: &Path) -> Option<Note> {
        name_of(folder).and_then(|name| self.held().get(name).copied())
    }

    /// The number noted for a folder's name, none for a name the host set nothing aside under.
    pub(super) fn number(&self, folder: &Path) -> Option<u64> {
        self.noted(folder).map(|noted| noted.number)
    }

    /// Since when a folder is looked through before it is deleted, none for one that is not.
    pub(super) fn since(&self, folder: &Path) -> Option<Since> {
        self.noted(folder).and_then(|noted| noted.since)
    }

    /// Notes that a folder was looked through, since its own deletion then changes the times in it.
    /// Input: the folder.
    pub(super) fn looked_through(&self, folder: &Path) {
        let mut held = self.held();
        let noted = name_of(folder).and_then(|name| held.get_mut(name));
        if noted.is_some_and(|noted| noted.since.take().is_some()) {
            self.saved_or_told(&held);
        }
    }

    /// Whether the host set a folder aside: its name and its number are those of one note.
    pub(super) fn has(&self, folder: &Path) -> bool {
        let noted = self.number(folder);
        noted.is_some_and(|noted| number_of(folder).is_ok_and(|number| number == noted))
    }

    /// Drops the note of a folder that is gone or was not moved. Input: the folder.
    pub(super) fn drop(&self, folder: &Path) {
        let mut held = self.held();
        if name_of(folder).is_some_and(|name| held.remove(name).is_some()) {
            self.saved_or_told(&held);
        }
    }

    /// Drops every note but those of the folders found. Input: these.
    pub(super) fn keep(&self, found: &[PathBuf]) {
        let mut held = self.held();
        let before = held.len();
        held.retain(|name, _| found.iter().any(|folder| name_of(folder) == Some(name)));
        if held.len() != before {
            self.saved_or_told(&held);
        }
    }

    fn saved_or_told(&self, held: &BTreeMap<String, Note>) {
        if let Err(error) = self.save(held) {
            eprintln!("agents_set_aside_unwritten {error}");
        }
    }

    fn save(&self, held: &BTreeMap<String, Note>) -> io::Result<()> {
        let next = self.file.with_extension("next");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&next)?;
        file.write_all(&serde_json::to_vec(held)?)?;
        fs::rename(&next, &self.file)
    }
}
