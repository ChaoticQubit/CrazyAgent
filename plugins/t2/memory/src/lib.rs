#![no_std]
#![forbid(unsafe_code)]
//! The owner's notes, kept for the agents they are given to.

extern crate alloc;

mod agent;
mod import;
mod launch;
mod notes;

use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::memory::{
    Imported, MemoryChanged, MemorySettings, NotePage, Proposed, Recalled, Serve,
    emit_memory_changed,
};
use sdk::generated::{folders, storage};
use sdk::launch::{Asked, Bundle};

use crate::notes::Store;

/// The plugin's server for the `memory` stem.
pub struct Memory;

/// The served provider the host's generated `served()` names for the `memory` stem.
pub static MEMORY: Memory = Memory;

/// What the plugin's `launch` gives one agent. Inputs: the host bound to this plugin and
/// the launch. Output: the approved notes as one section, none when there is none, or the
/// store's refusal.
pub fn launch(host: &dyn sdk::Host, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
    launch::given(&Live(host), asked)
}

/// Deletes a removed project's notes, so a later project with its id has none of them.
/// Inputs: the host bound to this plugin and the project. Output: nothing, or the store's
/// refusal.
pub fn forget_project(host: &dyn sdk::Host, project: &str) -> Result<(), Refusal> {
    notes::forget(&mut Live(host), project)
}

struct Live<'a>(&'a dyn sdk::Host);

impl Store for Live<'_> {
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        storage::get(self.0, key.into())
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        storage::put(self.0, key.into(), value)
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        storage::remove(self.0, key.into()).map(drop)
    }

    fn keys(&self) -> Result<Vec<String>, Refusal> {
        let mut all = Vec::new();
        let mut after = None;
        loop {
            let page = storage::keys(self.0, after)?;
            after = page.keys.last().cloned();
            all.extend(page.keys);
            if !page.more || after.is_none() {
                return Ok(all);
            }
        }
    }
}

/// The app's copy of one picked folder.
struct Picked<'a>(&'a dyn sdk::Host, String);

impl import::Folder for Picked<'_> {
    fn files(&self) -> Result<Vec<(String, u64)>, Refusal> {
        let files = folders::files(self.0, self.1.clone()).map_err(|refusal| match refusal {
            Refusal::Failed { code } if code == "cap_output_too_large" => Refusal::Rejected {
                code: "memory_folder_files".into(),
            },
            other => other,
        })?;
        Ok(files
            .into_iter()
            .map(|file| (file.path, file.bytes))
            .collect())
    }

    fn bytes(&self, path: &str) -> Result<Vec<u8>, Refusal> {
        let mut all = Vec::new();
        loop {
            let from = all.len() as u64;
            let part = folders::read(self.0, self.1.clone(), path.into(), from)?;
            all.extend_from_slice(&part.data);
            if !part.more || part.data.is_empty() {
                return Ok(all);
            }
        }
    }
}

/// Tells the screens the notes changed, once the change is stored.
fn told(host: &dyn sdk::Host, done: Result<(), Refusal>) -> Result<(), Refusal> {
    done?;
    emit_memory_changed(host, &MemoryChanged { changed: true })
}

impl Serve for Memory {
    /// Serves memory.notes.
    fn notes(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: Option<String>,
        search: Option<String>,
        after: Option<String>,
    ) -> Result<NotePage, Refusal> {
        notes::page(
            &Live(host),
            project.as_deref(),
            search.as_deref(),
            after.as_deref(),
        )
    }

    /// Serves memory.add.
    fn add(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: Option<String>,
        text: String,
    ) -> Result<(), Refusal> {
        told(host, notes::add(&mut Live(host), project, &text))
    }

    /// Serves memory.approve.
    fn approve(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        shown: String,
        text: Option<String>,
    ) -> Result<(), Refusal> {
        let done = notes::approve(&mut Live(host), &id, &shown, text.as_deref());
        told(host, done)
    }

    /// Serves memory.save_unchecked.
    fn save_unchecked(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        shown: String,
    ) -> Result<(), Refusal> {
        told(host, notes::keep_unchecked(&mut Live(host), &id, &shown))
    }

    /// Serves memory.remove.
    fn remove(&self, host: &dyn sdk::Host, _: &'static str, id: String) -> Result<(), Refusal> {
        told(host, notes::remove(&mut Live(host), &id))
    }

    /// Serves memory.place.
    fn place(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        id: String,
        project: Option<String>,
    ) -> Result<(), Refusal> {
        told(host, notes::place(&mut Live(host), &id, project))
    }

    /// Serves memory.settings.
    fn settings(&self, host: &dyn sdk::Host, _: &'static str) -> Result<MemorySettings, Refusal> {
        agent::settings(&Live(host))
    }

    /// Serves memory.save_settings.
    fn save_settings(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        settings: MemorySettings,
    ) -> Result<(), Refusal> {
        told(host, agent::save_settings(&mut Live(host), &settings))
    }

    /// Serves memory.propose.
    fn propose(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        agent: String,
        everywhere: bool,
        text: String,
    ) -> Result<Proposed, Refusal> {
        let kept = agent::propose(&mut Live(host), &project, &agent, everywhere, &text)?;
        told(host, Ok(()))?;
        Ok(kept)
    }

    /// Serves memory.recall.
    fn recall(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        query: String,
    ) -> Result<Recalled, Refusal> {
        agent::recall(&Live(host), &project, &query)
    }

    /// Serves memory.preview_folder.
    fn preview_folder(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        folder: String,
    ) -> Result<Imported, Refusal> {
        import::preview(&Live(host), &project, &Picked(host, folder))
    }

    /// Serves memory.drop_folder, whose copy the host throws away once this has answered.
    fn drop_folder(&self, _: &dyn sdk::Host, _: &'static str, _: String) -> Result<(), Refusal> {
        Ok(())
    }

    /// Serves memory.import_folder.
    fn import_folder(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: String,
        folder: String,
    ) -> Result<Imported, Refusal> {
        let done = import::import(&mut Live(host), &project, &Picked(host, folder))?;
        told(host, Ok(()))?;
        Ok(done)
    }
}
