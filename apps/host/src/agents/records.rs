use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use kernel_storage::private_files;
use serde::{Deserialize, Deserializer, Serialize};

use super::terminal::SESSION_TASK;
use super::writer::Writer;

/// The most record files read at start.
const RECORDS_MAX: usize = 4096;

/// The most bytes of one record file.
const RECORD_BYTES_MAX: u64 = 256 * 1024;

/// The name of the file that says an agent's session is untouched.
fn marker(id: &str) -> String {
    format!("{id}.untouched")
}

/// The name of the file that says a workflow run started an agent.
fn started_by_workflow(id: &str) -> String {
    format!("{id}.workflow")
}

/// The name of the file that says why an agent's conversation is not all there.
fn conversation(id: &str) -> String {
    format!("{id}.conversation")
}

/// The name of the file that says which hidden folders an agent's graph copy was made for.
fn graph_copy(id: &str) -> String {
    format!("{id}.graph")
}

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

/// How far the deletion of an agent's copy is.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Removal {
    /// None has begun, or one is over with the copy as it was or made again.
    #[default]
    None,
    /// It goes on, and the next host finishes it when this one stops.
    Going,
    /// It failed, and a part of the copy may be gone. Only the owner has it tried again.
    Failed,
}

/// Reads how far a deletion is. A record that says only that one had begun does not tell one that
/// was cut short from one that failed, so it counts as failed.
fn removal<'de, D: Deserializer<'de>>(from: D) -> Result<Removal, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Read {
        Begun(bool),
        Is(Removal),
    }
    Ok(match Read::deserialize(from)? {
        Read::Begun(true) => Removal::Failed,
        Read::Begun(false) => Removal::None,
        Read::Is(removal) => removal,
    })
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
    /// The agent's last commit when its changes were set aside, which `kept` holds and a restore
    /// puts its branch on; none for a copy with a git folder of its own.
    #[serde(default)]
    pub(crate) kept_head: Option<String>,
    /// The branch's commit before and after an accept, while it can be undone.
    #[serde(default)]
    pub(crate) accepted: Option<(String, String)>,
    /// When the changes were accepted, in milliseconds since the epoch.
    #[serde(default)]
    pub(crate) accepted_at_ms: u64,
    /// Whether the agent's copy was written to after its accept or could not be deleted, so only the
    /// owner removes it.
    #[serde(default)]
    pub(crate) copy_changed: bool,
    /// How far the deletion of the agent's copy is.
    #[serde(default, alias = "copy_goes", deserialize_with = "removal")]
    pub(crate) removal: Removal,
    /// When that deletion began, for a discard the moment before the last look at the folders of the
    /// copy, in milliseconds since the epoch, or 0 when the record does not say.
    #[serde(default)]
    pub(crate) removal_ms: u64,
    /// The moment up to which what is in the copy was read for that deletion, or 0 when it goes as it
    /// is or the record does not say.
    #[serde(default)]
    pub(crate) read_ms: u64,
    /// The chosen branch an accept landed on, none when it went to `target`.
    #[serde(default)]
    pub(crate) landed_on: Option<String>,
    /// The commit the agent first started from, which an update leaves as it is.
    #[serde(default)]
    pub(crate) started_from: Option<String>,
    /// The commits earlier updates brought in that a later one no longer held.
    #[serde(default)]
    pub(crate) brought: Vec<String>,
    /// Whether the run is the project's own session and no agent at a task; none in a record
    /// written before the role was kept.
    #[serde(default)]
    pub(crate) session: Option<bool>,
    /// What could last write the agent's copy.
    #[serde(default)]
    pub(crate) writer: Writer,
}

impl Record {
    /// Whether the run is the project's own session. A record that kept no role is read by
    /// its task. Output: the answer.
    pub(crate) fn is_session(&self) -> bool {
        self.session.unwrap_or(self.task == SESSION_TASK)
    }
}

/// The records of one host, one file each, in a folder only the host's user can read.
pub(crate) struct Records {
    folder: PathBuf,
    held: BTreeMap<String, Record>,
    /// The agents with a marker file saying nobody has typed into their session. An agent
    /// without one counts as typed into.
    untouched: BTreeSet<String>,
    /// The agents found recorded as running when the folder was opened.
    cut_off: Vec<String>,
    /// Whether a record file was there that could not be read.
    unread: bool,
}

impl Records {
    /// Opens the folder, making it when absent, and reads every record. An agent recorded as
    /// running by a host that has ended reads as stopped. Input: the folder. Output: the
    /// records, or the disk error.
    pub(crate) fn open(folder: &Path) -> io::Result<Self> {
        private_files::make_folder(folder)?;
        let mut held = BTreeMap::new();
        let mut untouched = BTreeSet::new();
        let mut cut_off = Vec::new();
        let mut unread = false;
        for (count, entry) in fs::read_dir(folder)?.enumerate() {
            if count == RECORDS_MAX {
                unread = true;
                break;
            }
            let path = entry?.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let plain = fs::symlink_metadata(&path)
                .is_ok_and(|found| found.is_file() && found.len() <= RECORD_BYTES_MAX);
            let read = plain
                .then(|| private_files::read(&path).ok())
                .flatten()
                .and_then(|bytes| serde_json::from_slice::<Record>(&bytes).ok());
            let Some(mut record) = read else {
                eprintln!("agent_record_unreadable file={}", path.display());
                unread = true;
                continue;
            };
            if record.state == State::Running {
                record.state = State::Stopped;
                cut_off.push(record.id.clone());
            }
            record.terminal |= record.is_session();
            if folder.join(marker(&record.id)).is_file() {
                untouched.insert(record.id.clone());
            }
            held.insert(record.id.clone(), record);
        }
        Ok(Self {
            folder: folder.to_path_buf(),
            held,
            untouched,
            cut_off,
            unread,
        })
    }

    /// Whether every record file of the folder was read.
    pub(crate) fn all_read(&self) -> bool {
        !self.unread
    }

    /// The agents an ended host left recorded as running, given once.
    pub(crate) fn take_cut_off(&mut self) -> Vec<String> {
        std::mem::take(&mut self.cut_off)
    }

    /// Whether the host started an agent's session and nobody has typed into it. Input: the
    /// id. Output: true only when that is known.
    pub(crate) fn untouched(&self, id: &str) -> bool {
        self.untouched.contains(id)
    }

    /// Saves whether a session is untouched, on disk before it answers when it stops being
    /// so. Inputs: the id of an agent held and the answer. Output: done, or the disk error.
    pub(crate) fn set_untouched(&mut self, id: &str, untouched: bool) -> io::Result<()> {
        if untouched && self.held.contains_key(id) {
            private_files::emptied(&self.folder.join(marker(id)))?;
            self.untouched.insert(id.to_owned());
        } else if !untouched && self.untouched.contains(id) {
            fs::remove_file(self.folder.join(marker(id)))?;
            private_files::sync_folder(&self.folder)?;
            self.untouched.remove(id);
        }
        Ok(())
    }

    /// Keeps that a workflow run started an agent. Input: the id of an agent held. Output:
    /// done, or the disk error.
    pub(crate) fn note_workflow(&self, id: &str) -> io::Result<()> {
        private_files::emptied(&self.folder.join(started_by_workflow(id))).map(drop)
    }

    /// Whether a workflow run started an agent. Input: the id of an agent held.
    pub(crate) fn workflow(&self, id: &str) -> bool {
        self.folder.join(started_by_workflow(id)).exists()
    }

    /// Keeps what an agent's graph copy was made for: the digest of the folders hidden
    /// from it, or empty while it holds no copy and is owed one. Inputs: the id and that.
    /// Output: done, or the disk error.
    pub(crate) fn note_graph(&self, id: &str, made_for: &str) -> io::Result<()> {
        self.placed(&graph_copy(id), made_for.as_bytes())
    }

    /// What was last kept of an agent's graph copy, none for an agent that was never to have
    /// one. Input: the id of an agent held. Output: that, or why the note cannot be read.
    pub(crate) fn graph_note(&self, id: &str) -> io::Result<Option<String>> {
        match fs::read_to_string(self.folder.join(graph_copy(id))) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            read => read.map(Some),
        }
    }

    /// Has an agent's record say why its conversation is not all there, or say nothing.
    /// Inputs: the id of an agent held and a fixed code. A failed write is only logged.
    pub(crate) fn note_conversation(&mut self, id: &str, code: Option<&str>) {
        if !self.held.contains_key(id) {
            return;
        }
        let file = self.folder.join(conversation(id));
        let written = match code {
            Some(code) => fs::write(&file, code),
            None => match fs::remove_file(&file) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                removed => removed,
            },
        };
        if written.is_err() {
            eprintln!("agent_record_unwritten id={id}");
        }
    }

    /// One agent's record. Input: the id, used as a key and never as a path. Output: it.
    pub(crate) fn get(&self, id: &str) -> Option<&Record> {
        self.held.get(id)
    }

    /// Whether an agent is seen to have no record: none is held and its file is not there. One
    /// that cannot be looked at or read is not absent. Input: the agent's id.
    pub(crate) fn is_absent(&self, id: &str) -> bool {
        let file = self.folder.join(format!("{id}.json"));
        !self.held.contains_key(id)
            && fs::symlink_metadata(file)
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    }

    /// Forgets a record. Input: the id of one held. Output: nothing, or the disk error.
    pub(crate) fn remove(&mut self, id: &str) -> io::Result<()> {
        if self.held.contains_key(id) {
            self.set_untouched(id, false)?;
            self.note_conversation(id, None);
            for name in [started_by_workflow(id), graph_copy(id)] {
                if let Err(error) = fs::remove_file(self.folder.join(name))
                    && error.kind() != io::ErrorKind::NotFound
                {
                    return Err(error);
                }
            }
            fs::remove_file(self.folder.join(format!("{id}.json")))?;
            self.held.remove(id);
        }
        Ok(())
    }

    /// Every record, in id order. Output: the records.
    pub(crate) fn all(&self) -> impl Iterator<Item = &Record> {
        self.held.values()
    }

    /// The agents at work in each project: its running agents, its terminal session not
    /// counted. Output: the project ids in order with their counts, none with zero.
    pub(crate) fn running(&self) -> BTreeMap<&str, u32> {
        let mut counted = BTreeMap::new();
        let work = self
            .all()
            .filter(|record| record.state == State::Running && !record.is_session());
        for record in work {
            *counted.entry(record.project.as_str()).or_insert(0) += 1;
        }
        counted
    }

    /// The folder the records are in. Output: the folder.
    pub(crate) fn folder(&self) -> &Path {
        &self.folder
    }

    /// Keeps a record in memory alone, when what will write it is on disk already.
    pub(crate) fn hold(&mut self, record: Record) {
        self.held.insert(record.id.clone(), record);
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
        self.placed(&format!("{}.json", record.id), &bytes)?;
        self.held.insert(record.id.clone(), record);
        Ok(())
    }

    /// Puts a file in place of the last one of its name, which stays whole until the new one
    /// is on disk. Inputs: the name and the bytes. Output: done, or the disk error.
    fn placed(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let next = self.folder.join(format!("{name}.next"));
        private_files::replace(&self.folder.join(name), &next, |file| file.write_all(bytes))
    }
}

#[cfg(test)]
#[path = "records_tests.rs"]
mod tests;
