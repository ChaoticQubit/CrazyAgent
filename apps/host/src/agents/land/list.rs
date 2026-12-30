use std::collections::BTreeSet;
use std::fs::{self, File, Metadata};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::super::records::Record;
use super::below::{Below, Mark, folders_of};

const FOLDER: &str = "landings";
const UNWRITTEN: &str = "agents_record_write_failed";
const UNREADABLE: &str = "agents_landing_list_unreadable";

/// The lock git holds a project's index with, below its git folder.
pub(crate) const INDEX_LOCK: &[u8] = b"index.lock";

/// A name or path as its bytes, which need not be text.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Bytes(pub(crate) Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let text = String::deserialize(from)?;
        let bytes = STANDARD.decode(text).map_err(serde::de::Error::custom)?;
        Ok(Self(bytes))
    }
}

/// What tells one lock file from a later one of its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Same {
    device: u64,
    number: u64,
    made: Option<(u64, u32)>,
}

impl Same {
    pub(crate) fn of(found: &Metadata) -> Self {
        let made = found.created().ok();
        let made = made.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        Self {
            device: found.dev(),
            number: found.ino(),
            made: made.map(|since| (since.as_secs(), since.subsec_nanos())),
        }
    }

    /// Whether the file at a path is this one. Inputs: the folder it is below and the path.
    /// Output: the answer, or the error of a file that cannot be looked at.
    pub(crate) fn is(&self, below: &Below, path: &[u8]) -> io::Result<bool> {
        let Some(file) = below.file(path)? else {
            return Ok(false);
        };
        Ok(Self::of(&file.metadata()?) == *self)
    }
}

/// What the owner had at a path, with the name the disk had for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Was {
    Nothing,
    Folder(u32),
    Thing(Bytes, Mark),
}

/// What a change puts at a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Now {
    Nothing,
    Folder,
    Thing(Mark),
}

/// One path a change writes or removes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub(crate) path: Bytes,
    pub(crate) was: Was,
    pub(crate) now: Now,
}

/// A folder some path of a change is in, with its name and mode on disk, none when absent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Folder {
    pub(crate) path: Bytes,
    pub(crate) had: Option<(Bytes, u32)>,
}

/// How far a change is. Once it is seen to have moved its branch it is only ever finished,
/// and once it is being taken back it is only ever undone, whatever the branch does
/// afterwards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Stage {
    /// The list does not say; what the change left on the disk does.
    #[default]
    Open,
    /// The project's files and next index are whole, and the branch is next.
    Ready,
    /// The change is being taken back.
    Back,
    Moved,
    /// Its branch has moved and the agent's record is saved.
    Saved,
}

/// One change of a project's branch, index and files, as the disk keeps it until all of it
/// is done or undone.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct List {
    /// The name of the change's own folders and files.
    pub(crate) name: String,
    pub(crate) root: PathBuf,
    pub(crate) branch: String,
    /// The commit the branch is on, none for one with no commit yet.
    pub(crate) old: Option<String>,
    /// The commit the branch goes to, once it is known.
    pub(crate) new: Option<String>,
    /// Whether the change takes back a commit rather than adds one.
    pub(crate) back: bool,
    #[serde(default)]
    pub(crate) stage: Stage,
    /// The project's index lock while the change holds it.
    pub(crate) lock: Option<Same>,
    /// The agent's record once the change is done, none for the owner's own commit.
    pub(crate) record: Option<Record>,
    /// The paths that may still have to be put back or cleaned up.
    pub(crate) entries: Vec<Entry>,
    pub(crate) folders: Vec<Folder>,
}

/// A list on disk, removed with this value unless it is kept or the project's index lock is
/// still the change's own or cannot be looked at.
pub(crate) struct Noted {
    file: PathBuf,
    pub(crate) list: List,
    pub(crate) keep: bool,
}

impl Noted {
    /// Writes a new list. Inputs: the host's state folder and the list. Output: it, on disk,
    /// or the refusal.
    pub(crate) fn new(state_root: &Path, list: List) -> Result<Self, &'static str> {
        let folder = state_root.join(FOLDER);
        let made = fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&folder);
        made.map_err(|_| UNWRITTEN)?;
        let noted = Self {
            file: folder.join(format!("{}.json", list.name)),
            list,
            keep: false,
        };
        noted.write()?;
        Ok(noted)
    }

    /// Writes the list as it is now, whole and on the disk before this answers.
    pub(crate) fn write(&self) -> Result<(), &'static str> {
        let written = || -> io::Result<()> {
            let bytes = serde_json::to_vec(&self.list)?;
            let next = self.file.with_extension("next");
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&next)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            fs::rename(&next, &self.file)?;
            let folder = self.file.parent().ok_or(io::ErrorKind::NotFound)?;
            File::open(folder)?.sync_all()
        };
        written().map_err(|error| {
            eprintln!("{UNWRITTEN} {}", error.kind());
            UNWRITTEN
        })
    }

    /// Leaves only the paths a pass could not settle in the list and keeps it on the disk.
    /// Input: those paths.
    pub(crate) fn keep_only(&mut self, unsettled: &BTreeSet<Vec<u8>>) {
        self.keep = true;
        let list = &mut self.list;
        list.entries
            .retain(|entry| unsettled.contains(&entry.path.0));
        let needed: BTreeSet<&[u8]> = list
            .entries
            .iter()
            .flat_map(|entry| folders_of(&entry.path.0))
            .collect();
        list.folders.retain(|folder| {
            let path = &folder.path.0;
            unsettled.contains(path) || needed.contains(path.as_slice())
        });
        let _ = self.write();
    }

    /// Every list on disk, each kept until it is settled. Input: the host's state folder.
    /// Output: those the disk gives, and whether they are all there are.
    pub(crate) fn all(state_root: &Path) -> (Vec<Self>, bool) {
        let mut files = Vec::new();
        let mut whole = true;
        let mut unread = |file: &Path, error: &io::Error| {
            if error.kind() != io::ErrorKind::NotFound {
                eprintln!("{UNREADABLE} file={} {}", file.display(), error.kind());
                whole = false;
            }
        };
        let folder = state_root.join(FOLDER);
        match fs::read_dir(&folder) {
            Err(error) => unread(&folder, &error),
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Err(error) => unread(&folder, &error),
                        Ok(entry) => files.push(entry.path()),
                    }
                }
            }
        }
        files.retain(|file| file.extension().is_some_and(|end| end == "json"));
        files.sort();
        let mut all = Vec::new();
        for file in files {
            match Self::read(&file) {
                Err(error) => unread(&file, &error),
                Ok(None) => eprintln!("{UNREADABLE} file={}", file.display()),
                Ok(Some(list)) => all.push(Self {
                    file,
                    list,
                    keep: true,
                }),
            }
        }
        (all, whole)
    }

    /// The list a file holds, none when it holds something else.
    fn read(file: &Path) -> io::Result<Option<List>> {
        if !fs::symlink_metadata(file)?.is_file() {
            return Ok(None);
        }
        Ok(serde_json::from_slice(&fs::read(file)?).ok())
    }

    /// Whether the change's own lock is off the project's index, no when that cannot be told.
    fn unlocked(&self) -> bool {
        let Some(lock) = self.list.lock else {
            return true;
        };
        let git = match Below::open(&self.list.root).and_then(|root| root.below(b".git")) {
            Ok(Some(git)) => git,
            Ok(None) => return true,
            Err(error) => return error.kind() == io::ErrorKind::NotFound,
        };
        matches!(lock.is(&git, INDEX_LOCK), Ok(false))
    }
}

impl Drop for Noted {
    fn drop(&mut self) {
        if !self.keep && !std::thread::panicking() && self.unlocked() {
            let _ = fs::remove_file(&self.file);
        }
    }
}
