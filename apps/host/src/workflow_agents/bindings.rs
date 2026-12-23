use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crazyagent_plugin_workflow::AgentStep;
use serde::{Deserialize, Serialize};

/// The most bytes of one binding file.
const BINDING_BYTES_MAX: u64 = 512 * 1024;

/// How an agent's run ended: the reply of a run that succeeded, or why it did not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum End {
    Replied(String),
    Failed(String),
}

/// The one agent a workflow step was given. No agent id means the step was claimed and the
/// launch never reported back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Binding {
    pub(super) run: u64,
    pub(super) step: u32,
    pub(super) item: Option<u16>,
    pub(super) block: String,
    pub(super) project: String,
    pub(super) role: String,
    pub(super) item_text: Option<String>,
    pub(super) agent: Option<String>,
    pub(super) end: Option<End>,
}

/// The identity of a step: its run, step and fan-out item.
pub(super) type Key = (u64, u32, Option<u16>);

impl Binding {
    pub(super) fn claim(step: &AgentStep) -> Self {
        Self {
            run: step.run,
            step: step.step,
            item: step.item,
            block: step.block.clone(),
            project: step.project.clone(),
            role: step.role.clone(),
            item_text: step.item_text.clone(),
            agent: None,
            end: None,
        }
    }

    pub(super) fn key(&self) -> Key {
        (self.run, self.step, self.item)
    }
}

/// The bindings, one file each, so a restarted host knows what it had launched.
pub(super) struct Bindings {
    folder: PathBuf,
    held: BTreeMap<Key, Binding>,
}

impl Bindings {
    /// Opens the folder, creating it, and reads every binding in it.
    pub(super) fn open(folder: &Path) -> io::Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
        let mut held = BTreeMap::new();
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let plain = fs::symlink_metadata(&path)
                .is_ok_and(|found| found.is_file() && found.len() <= BINDING_BYTES_MAX);
            let read = plain
                .then(|| fs::read(&path).ok())
                .flatten()
                .and_then(|bytes| serde_json::from_slice::<Binding>(&bytes).ok());
            match read {
                Some(binding) => {
                    held.insert(binding.key(), binding);
                }
                None => eprintln!("workflow_binding_unreadable file={}", path.display()),
            }
        }
        Ok(Self {
            folder: folder.to_path_buf(),
            held,
        })
    }

    pub(super) fn get(&self, key: Key) -> Option<&Binding> {
        self.held.get(&key)
    }

    pub(super) fn all(&self) -> impl Iterator<Item = &Binding> {
        self.held.values()
    }

    fn path(&self, (run, step, item): Key) -> PathBuf {
        let item = item.map_or_else(|| "x".to_owned(), |item| item.to_string());
        self.folder.join(format!("{run}-{step}-{item}.json"))
    }

    /// Writes a binding over the one of its step, whole or not at all.
    pub(super) fn put(&mut self, binding: Binding) -> io::Result<()> {
        let path = self.path(binding.key());
        let next = path.with_extension("next");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&next)?;
        file.write_all(&serde_json::to_vec(&binding)?)?;
        file.sync_all()?;
        fs::rename(&next, &path)?;
        self.held.insert(binding.key(), binding);
        Ok(())
    }

    pub(super) fn remove(&mut self, key: Key) -> io::Result<()> {
        match fs::remove_file(self.path(key)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        self.held.remove(&key);
        Ok(())
    }
}
