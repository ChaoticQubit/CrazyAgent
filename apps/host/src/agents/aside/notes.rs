use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The file, in the folder of the agents' records, that says what the host set aside.
const FILE: &str = "set-aside.folders";

/// The folders the host set aside and has not deleted whole, each by its name and its number on
/// its disk. A folder under another name, or one that came to have such a name later, is not the
/// host's. The number stays when a project moves on its disk. On another disk it is a new one, so
/// what was set aside there is the owner's to remove.
pub(super) struct Notes {
    file: PathBuf,
    folders: Mutex<BTreeMap<String, u64>>,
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

    fn held(&self) -> MutexGuard<'_, BTreeMap<String, u64>> {
        self.folders.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes a folder that is about to be set aside. Inputs: the folder and what makes a name of
    /// a time. Output: the name it is noted under, which no other has, or why it cannot be looked
    /// at. A note that cannot be written is only logged: this host deletes the folder all the
    /// same, and the next one leaves it to the owner.
    pub(super) fn add(&self, folder: &Path, named: impl Fn(u128) -> String) -> io::Result<String> {
        let number = number_of(folder)?;
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let mut time = since.map_or(0, |since| since.as_nanos());
        let mut held = self.held();
        while held.contains_key(&named(time)) {
            time += 1;
        }
        let name = named(time);
        held.insert(name.clone(), number);
        self.saved_or_told(&held);
        Ok(name)
    }

    /// The number noted for a folder's name, none for a name the host set nothing aside under.
    pub(super) fn number(&self, folder: &Path) -> Option<u64> {
        name_of(folder).and_then(|name| self.held().get(name).copied())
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

    fn saved_or_told(&self, held: &BTreeMap<String, u64>) {
        if let Err(error) = self.save(held) {
            eprintln!("agents_set_aside_unwritten {error}");
        }
    }

    fn save(&self, held: &BTreeMap<String, u64>) -> io::Result<()> {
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
