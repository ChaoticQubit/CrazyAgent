#![no_std]
#![forbid(unsafe_code)]
//! The owner's skills and hooks, kept for the agents they are given to.

extern crate alloc;

mod header;
mod hooks;
mod import;
mod skills;

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::packs::{
    FoundSkills, Hook, HookFolder, HookGroup, HookProblem, ImportedSkill, ListedHook, LookedSkill,
    PacksChanged, Serve, Skill, SkillDetail, SkillFile, WantedSkill, emit_packs_changed,
};
use sdk::generated::{folders, storage};
use sdk::launch::{Asked, Bundle};

pub use crate::import::Copied;
use crate::skills::Store;

/// The plugin's server for the `packs` stem.
pub struct Packs;

/// The served provider the host's generated `served()` names for the `packs` stem.
pub static PACKS: Packs = Packs;

/// What the plugin's `launch` gives one agent. Inputs: the host bound to this plugin and
/// the launch. Output: the skills and hooks that are on, or the store's refusal.
pub fn launch(host: &dyn sdk::Host, asked: &Asked<'_>) -> Result<Bundle, Refusal> {
    skills::given(&Live(host), asked)
}

/// Copies and checks the skills of a confirmed import, which can take long, without reading or
/// writing the plugin's store. Inputs: a host bound to this plugin and the skills. Output: them,
/// for [`recorded`].
pub fn copied(host: &dyn sdk::Host, wanted: &[WantedSkill]) -> Vec<Copied> {
    import::copy(&Live(host), &mut Live(host), wanted)
}

/// Adds the copied skills to the plugin's store and tells the screens, reading none of their
/// files. Inputs: a host acting for `packs.import_skills`, the one project they are for, none
/// for every one, and the skills. Output: what became of each, in order, or the store's refusal.
pub fn recorded(
    host: &dyn sdk::Host,
    project: Option<&str>,
    copied: Vec<Copied>,
) -> Result<Vec<ImportedSkill>, Refusal> {
    told(host, import::add(&mut Live(host), project, copied))
}

/// The ids of the kept folders that a skill or hook of the owner names. Input: a host bound to
/// this plugin. Output: them, or a refusal when any record cannot be read.
pub fn held(host: &dyn sdk::Host) -> Result<BTreeSet<String>, Refusal> {
    skills::held(&Live(host))
}

/// Whether a skill with this description can be added, as far as its characters go.
pub fn line_kept(line: &str) -> bool {
    sdk::text::plain(&sdk::text::coded(line))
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

impl import::Tools for Live<'_> {
    fn found(&self, tool: &str, from: u32) -> Result<folders::FoundFolders, Refusal> {
        folders::found(self.0, tool.into(), from)
    }

    fn look(&self, tool: &str, folder: &str) -> Result<folders::LookedFolder, Refusal> {
        folders::look_found(self.0, tool.into(), folder.into())
    }

    fn keep(&mut self, tool: &str, folder: &str) -> Result<folders::KeptFolder, Refusal> {
        folders::keep_found(self.0, tool.into(), folder.into())
    }
}

/// Tells the screens a skill or hook changed, once the change is stored.
fn told<T>(host: &dyn sdk::Host, done: Result<T, Refusal>) -> Result<T, Refusal> {
    let done = done?;
    emit_packs_changed(host, &PacksChanged { changed: true })?;
    Ok(done)
}

fn told_as(problem: hooks::Problem) -> HookProblem {
    HookProblem {
        what: problem.what.into(),
        name: problem.name,
    }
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

    /// Serves packs.find_skills.
    fn find_skills(&self, host: &dyn sdk::Host, _: &'static str) -> Result<FoundSkills, Refusal> {
        import::find(&Live(host), &Live(host))
    }

    /// Serves packs.look_skills.
    fn look_skills(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        picked: Vec<WantedSkill>,
    ) -> Result<Vec<LookedSkill>, Refusal> {
        Ok(import::look(&Live(host), &picked))
    }

    /// Serves packs.import_skills.
    fn import_skills(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: Option<String>,
        wanted: Vec<WantedSkill>,
    ) -> Result<Vec<ImportedSkill>, Refusal> {
        let copied = import::copy(&Live(host), &mut Live(host), &wanted);
        recorded(host, project.as_deref(), copied)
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

    /// Serves packs.hooks.
    fn hooks(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: Option<String>,
    ) -> Result<Vec<HookGroup>, Refusal> {
        let listed = hooks::list(&Live(host), project.as_deref())?;
        Ok(listed
            .into_iter()
            .map(|group| HookGroup {
                claude_only: hooks::claude_only(group.hooks.iter().map(|(hook, ..)| hook)),
                name: group.name,
                project: group.project,
                on: group.on,
                on_here: group.on_here,
                hooks: group
                    .hooks
                    .into_iter()
                    .map(|(hook, on, on_here)| ListedHook {
                        problem: hook.fault().map(told_as),
                        event: hook.event,
                        matcher: hook.matcher,
                        command: hook.command,
                        timeout: hook.timeout,
                        on,
                        on_here,
                    })
                    .collect(),
            })
            .collect())
    }

    /// Serves packs.hooks_in.
    fn hooks_in(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        folder: String,
    ) -> Result<HookFolder, Refusal> {
        let found = hooks::look(&Live(host), &folder)?;
        Ok(HookFolder {
            claude_only: hooks::claude_only(found.hooks.iter()),
            name: found.name,
            description: found.description,
            hooks: found
                .hooks
                .into_iter()
                .map(|hook| Hook {
                    event: hook.event,
                    matcher: hook.matcher,
                    command: hook.command,
                    timeout: hook.timeout,
                })
                .collect(),
            refused: found.problems.into_iter().map(told_as).collect(),
        })
    }

    /// Serves packs.add_hooks.
    fn add_hooks(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        project: Option<String>,
        folder: String,
        name: String,
        hooks: Vec<Hook>,
    ) -> Result<(), Refusal> {
        let approved: Vec<hooks::Hook> = hooks
            .into_iter()
            .map(|hook| hooks::Hook {
                event: hook.event,
                matcher: hook.matcher,
                command: hook.command,
                timeout: hook.timeout,
            })
            .collect();
        let done = hooks::add(&mut Live(host), project, &folder, &name, &approved);
        told(host, done)
    }

    /// Serves packs.switch_hook.
    fn switch_hook(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        name: String,
        at: Option<u32>,
        project: Option<String>,
        on: bool,
    ) -> Result<(), Refusal> {
        let done = hooks::switch(&mut Live(host), &name, at, project.as_deref(), on);
        told(host, done)
    }

    /// Serves packs.remove_hooks.
    fn remove_hooks(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        name: String,
    ) -> Result<(), Refusal> {
        told(host, hooks::remove(&mut Live(host), &name))
    }

    /// Serves packs.leave_folder.
    fn leave_folder(
        &self,
        host: &dyn sdk::Host,
        _: &'static str,
        folder: String,
    ) -> Result<(), Refusal> {
        skills::let_go(&mut Live(host), &folder);
        Ok(())
    }
}
