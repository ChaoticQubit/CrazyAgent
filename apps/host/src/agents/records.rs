use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::terminal::SESSION_TASK;

/// The most record files read at start.
const RECORDS_MAX: usize = 4096;

/// The most bytes of one record file.
const RECORD_BYTES_MAX: u64 = 256 * 1024;

/// Where an agent is in its life.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Running,
    Stopped,
    Finished,
    Accepted,
    Discarded,
}

impl State {
    /// The state's wire word. Output: the word.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Finished => "finished",
            Self::Accepted => "accepted",
            Self::Discarded => "discarded",
        }
    }
}

/// What the host keeps about one agent across restarts. `root` is the project folder the
/// host resolved, never a caller's text.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Record {
    pub(crate) id: String,
    pub(crate) project: String,
    pub(crate) root: PathBuf,
    pub(crate) harness: String,
    pub(crate) task: String,
    pub(crate) state: State,
    pub(crate) branch: String,
    pub(crate) base: String,
    pub(crate) target: String,
    pub(crate) account: u64,
    /// Whether the last run was on a terminal. A record that does not say is one only when
    /// it is an interactive session.
    #[serde(default)]
    pub(crate) terminal: bool,
    /// When the last run started, in milliseconds since the epoch, or 0 when the record
    /// does not say.
    #[serde(default)]
    pub(crate) started_ms: u64,
    /// Whether the agent's copy has a git folder of its own, set when it was made.
    #[serde(default)]
    pub(crate) own_branch: bool,
    /// The commit holding the changes set aside, while they are.
    #[serde(default)]
    pub(crate) kept: Option<String>,
    /// The branch's commit before and after an accept, while it can be undone.
    #[serde(default)]
    pub(crate) accepted: Option<(String, String)>,
    /// When the changes were accepted, in milliseconds since the epoch.
    #[serde(default)]
    pub(crate) accepted_at_ms: u64,
    /// The chosen branch an accept landed on, none when it went to `target`.
    #[serde(default)]
    pub(crate) landed_on: Option<String>,
    /// The commit the agent first started from, which an update leaves as it is.
    #[serde(default)]
    pub(crate) started_from: Option<String>,
}

/// The records of one host, one file each, in a folder only the host's user can read.
pub(crate) struct Records {
    folder: PathBuf,
    held: BTreeMap<String, Record>,
}

impl Records {
    /// Opens the folder, making it when absent, and reads every record. An agent recorded as
    /// running by a host that has ended reads as stopped. Input: the folder. Output: the
    /// records, or the disk error.
    pub(crate) fn open(folder: &Path) -> io::Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
        let mut held = BTreeMap::new();
        for entry in fs::read_dir(folder)?.take(RECORDS_MAX) {
            let path = entry?.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let plain = fs::symlink_metadata(&path)
                .is_ok_and(|found| found.is_file() && found.len() <= RECORD_BYTES_MAX);
            let read = plain
                .then(|| fs::read(&path).ok())
                .flatten()
                .and_then(|bytes| serde_json::from_slice::<Record>(&bytes).ok());
            let Some(mut record) = read else {
                eprintln!("agent_record_unreadable file={}", path.display());
                continue;
            };
            if record.state == State::Running {
                record.state = State::Stopped;
            }
            record.terminal |= record.task == SESSION_TASK;
            held.insert(record.id.clone(), record);
        }
        Ok(Self {
            folder: folder.to_path_buf(),
            held,
        })
    }

    /// One agent's record. Input: the id, used as a key and never as a path. Output: it.
    pub(crate) fn get(&self, id: &str) -> Option<&Record> {
        self.held.get(id)
    }

    /// Forgets a record. Input: the id of one held. Output: nothing, or the disk error.
    pub(crate) fn remove(&mut self, id: &str) -> io::Result<()> {
        if self.held.contains_key(id) {
            fs::remove_file(self.folder.join(format!("{id}.json")))?;
            self.held.remove(id);
        }
        Ok(())
    }

    /// Every record, in id order. Output: the records.
    pub(crate) fn all(&self) -> impl Iterator<Item = &Record> {
        self.held.values()
    }

    /// The running agents of each project. Output: the project ids in order with their
    /// counts, none with zero.
    pub(crate) fn running(&self) -> BTreeMap<&str, u32> {
        let mut counted = BTreeMap::new();
        for record in self.all().filter(|record| record.state == State::Running) {
            *counted.entry(record.project.as_str()).or_insert(0) += 1;
        }
        counted
    }

    /// The folder the records are in. Output: the folder.
    pub(crate) fn folder(&self) -> &Path {
        &self.folder
    }

    /// Writes a record through a temporary file and a rename, then keeps it.
    /// Input: the record, whose id the host made. Output: done, or the disk error.
    pub(crate) fn put(&mut self, record: Record) -> io::Result<()> {
        assert!(
            record
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
            "a record id is a host-made name"
        );
        let bytes = serde_json::to_vec(&record)?;
        let next = self.folder.join(format!("{}.next", record.id));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&next)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&next, self.folder.join(format!("{}.json", record.id)))?;
        self.held.insert(record.id.clone(), record);
        Ok(())
    }
}

#[cfg(test)]
#[path = "records_tests.rs"]
mod tests;
