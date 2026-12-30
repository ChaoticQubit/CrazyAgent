#![no_std]
#![forbid(unsafe_code)]
//! The owner's skills and hooks, kept for the agents they are given to.

extern crate alloc;

mod header;
#[allow(dead_code)]
mod hooks;
mod skills;

use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::packs::{
    PacksChanged, Serve, Skill, SkillDetail, SkillFile, emit_packs_changed,
};
use sdk::generated::{folders, storage};
use sdk::launch::{Asked, Bundle};

use crate::skills::Store;

/// The plugin's server for the `packs` stem.
pub struct Packs;

/// The served provider the host's generated `served()` names for the `packs` stem.
pub static PACKS: Packs = Packs;

/// What the plugin's `launch` gives one agent. Inputs: the host bound to this plugin and
/// the launch. Output: the skills that are on, or the store's refusal.
pub fn launch(host: &dyn sdk::Host, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
    skills::given(&Live(host), asked)
}

/// Whether a skill with this description can be added, as far as its characters go.
pub fn line_kept(line: &str) -> bool {
    sdk::text::plain(line)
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

    fn files(&self, folder: &str) -> Result<Vec<(String, u64)>, Refusal> {
        let files = folders::files(self.0, folder.into())?;
        Ok(files
            .into_iter()
            .map(|file| (file.path, file.bytes))
            .collect())
    }

    fn read(&self, folder: &str, path: &str, from: u64) -> Result<(Vec<u8>, bool), Refusal> {
        let part = folders::read(self.0, folder.into(), path.into(), from)?;
        Ok((part.data, part.more))
    }

    fn drop_folder(&mut self, folder: &str) -> Result<(), Refusal> {
        folders::drop(self.0, folder.into()).map(|_| ())
    }
}

/// Tells the screens a skill changed, once the change is stored.
fn told<T>(host: &dyn sdk::Host, done: Result<T, Refusal>) -> Result<T, Refusal> {
    let done = done?;
    emit_packs_changed(host, &PacksChanged { changed: true })?;
    Ok(done)
}

impl Serve for Packs {
    /// Serves packs.skills.
    fn skills(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: Option<String>,
    ) -> Result<Vec<Skill>, Refusal> {
        let listed = skills::list(&Live(host), project.as_deref())?;
        Ok(listed
            .into_iter()
            .map(|skill| Skill {
                name: skill.name,
                description: skill.description,
                project: skill.project,
                on: skill.on,
                on_here: skill.on_here,
            })
            .collect())
    }

    /// Serves packs.skill.
    fn skill(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        name: String,
        from: u64,
    ) -> Result<SkillDetail, Refusal> {
        let detail = skills::detail(&Live(host), &name, from)?;
        Ok(SkillDetail {
            name: detail.name,
            description: detail.description,
            header: detail.header,
            text: detail.text,
            next: detail.next,
            files: detail
                .files
                .into_iter()
                .map(|(path, bytes)| SkillFile { path, bytes })
                .collect(),
        })
    }

    /// Serves packs.add_skill.
    fn add_skill(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: Option<String>,
        folder: String,
    ) -> Result<String, Refusal> {
        told(host, skills::add(&mut Live(host), project, &folder))
    }

    /// Serves packs.switch_skill.
    fn switch_skill(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        name: String,
        project: Option<String>,
        on: bool,
    ) -> Result<(), Refusal> {
        let done = skills::switch(&mut Live(host), &name, project.as_deref(), on);
        told(host, done)
    }

    /// Serves packs.remove_skill.
    fn remove_skill(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        name: String,
    ) -> Result<(), Refusal> {
        told(host, skills::remove(&mut Live(host), &name))
    }
}
