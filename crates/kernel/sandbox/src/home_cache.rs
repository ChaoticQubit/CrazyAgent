use crate::policy::{AgentAccess, HomeCaches};
use crate::tool_cache::{
    OPEN_FOLDER, digest, engine_folder, existing_engine_folder, existing_tools, names, set_aside,
};
use rustix::fs::{AtFlags, FileType, Mode};
use rustix::io::Errno;
use std::os::fd::OwnedFd;
use std::path::Path;

/// What every shelf's name starts with; no tool cache key does.
const SHELF: &str = "home-";
/// What a shelf of runs that could all write the owner's checkout ends with.
const WRITES: &str = "-writes";
/// The two folders carried, as the shelf names them.
const CACHE: &str = "cache";
const NPM: &str = "npm";
const AGENT_DIGEST: usize = 16;
const UNMOVED: &str = "home_cache_unmoved";

/// The least access of the runs that filled an agent's home caches: the lowest of their
/// levels, and whether every one of them could write the owner's checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Label {
    level: AgentAccess,
    writes: bool,
}

impl Label {
    /// The label of one run. Inputs: its level and whether it can write the owner's checkout;
    /// Full access always can.
    pub fn of(level: AgentAccess, writes_checkout: bool) -> Self {
        Self {
            level,
            writes: writes_checkout || level == AgentAccess::Full,
        }
    }

    /// Whether a run has more access than the runs that filled the caches.
    pub fn raised(self, run: Self) -> bool {
        run.level.wider_than(self.level) || (run.writes && !self.writes)
    }

    /// The least of two labels, which the caches carry after a run of the second.
    pub fn lower(self, other: Self) -> Self {
        Self {
            level: match self.level.wider_than(other.level) {
                true => other.level,
                false => self.level,
            },
            writes: self.writes && other.writes,
        }
    }

    fn shelf(self, agent: &str) -> String {
        let level = self.level.id().replace('_', "-");
        let writes = if self.writes { WRITES } else { "" };
        format!("{}{level}{writes}", prefix(agent))
    }

    fn every() -> impl Iterator<Item = Self> {
        AgentAccess::ALL
            .into_iter()
            .flat_map(|level| [false, true].map(|writes| Self { level, writes }))
    }
}

/// What the names of one agent's shelves start with.
fn prefix(agent: &str) -> String {
    format!("{SHELF}{}-", digest(agent, AGENT_DIGEST))
}

/// The names in a project's cache folder that are shelves of one agent, readable or not.
fn shelves(project: &OwnedFd, agent: &str) -> Result<Vec<String>, &'static str> {
    let prefix = prefix(agent);
    let mut found = names(project)?;
    found.retain(|name| name.starts_with(&prefix));
    Ok(found)
}

/// Sets aside every shelf of one agent. Inputs: the open tool cache folder, the open project
/// folder and the agent. Output: Ok once none is left under its name.
pub(crate) fn set_aside_shelves(
    tools: &OwnedFd,
    project: &OwnedFd,
    agent: &str,
) -> Result<(), &'static str> {
    for name in shelves(project, agent)? {
        set_aside(tools, project, &name)?;
    }
    Ok(())
}

/// Sets aside, in every project, the shelves of agents that are not one of those kept. Inputs:
/// the engine runtime folder and the ids of every agent that keeps its caches. Output: Ok, or
/// the last refusal's code, the other shelves still set aside.
pub fn set_aside_strays(runtime: &Path, kept: &[&str]) -> Result<(), &'static str> {
    let Some(tools) = existing_tools(runtime)? else {
        return Ok(());
    };
    let kept: Vec<String> = kept.iter().map(|agent| prefix(agent)).collect();
    let mut ended = Ok(());
    for name in names(&tools)? {
        if name.len() != 32 || !name.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }
        let Ok(Some(project)) = existing_engine_folder(&tools, &name) else {
            continue;
        };
        for shelf in names(&project)? {
            let stray = shelf.starts_with(SHELF) && !kept.iter().any(|one| shelf.starts_with(one));
            if stray {
                ended = set_aside(&tools, &project, &shelf).and(ended);
            }
        }
    }
    ended
}

/// Moves an agent home's `.cache` and `.npm/_cacache` to the shelf named by the label, each
/// only when it and its parents are real folders of this user. A shelf still there is set
/// aside first. The caller holds the agents lock, and every process of the run has ended.
/// Inputs: the engine runtime folder, the project as
/// [`project_folder`](crate::tool_cache::project_folder) names it, the agent, the label and
/// the home. Output: Ok, else a code, on which no shelf of the agent is left.
pub fn move_out(
    runtime: &Path,
    project: &str,
    agent: &str,
    label: Label,
    home: &Path,
) -> Result<(), &'static str> {
    let base = rustix::fs::open(runtime, OPEN_FOLDER, Mode::empty()).map_err(|_| UNMOVED)?;
    let tools = engine_folder(&base, crate::tool_cache::FOLDER)?;
    let owned = engine_folder(&tools, &digest(project, 32))?;
    set_aside_shelves(&tools, &owned, agent)?;
    let Ok(home) = rustix::fs::open(home, OPEN_FOLDER, Mode::empty()) else {
        return Ok(());
    };
    let cache = movable(&home, ".cache")?;
    let npm_home = match movable(&home, ".npm")? {
        true => Some(opened(&home, ".npm")?),
        false => None,
    };
    let npm = match &npm_home {
        Some(folder) => movable(folder, "_cacache")?,
        None => false,
    };
    if !cache && !npm {
        return Ok(());
    }
    let name = label.shelf(agent);
    let shelf = engine_folder(&owned, &name)?;
    let moved = (|| {
        if cache {
            moved(&home, ".cache", &shelf, CACHE)?;
        }
        if let (true, Some(folder)) = (npm, &npm_home) {
            moved(folder, "_cacache", &shelf, NPM)?;
        }
        Ok(())
    })();
    if moved.is_err() {
        set_aside(&tools, &owned, &name)?;
    }
    moved
}

/// Moves an agent's shelf into its new home when the choice gives this run those caches, else
/// sets it aside. Two shelves, an unreadable name and a failed move leave the run with empty
/// caches. The caller holds the agents lock, and the run's program has not started. Inputs:
/// the engine runtime folder, the project, the agent, the label of the run, the saved choice
/// and the new home. Output: the label of the caches now in the home, none when it got none,
/// or the code of what was unclear.
pub fn move_in(
    runtime: &Path,
    project: &str,
    agent: &str,
    run: Label,
    choice: HomeCaches,
    home: &Path,
) -> Result<Option<Label>, &'static str> {
    let Some(tools) = existing_tools(runtime)? else {
        return Ok(None);
    };
    let Some(owned) = existing_engine_folder(&tools, &digest(project, 32))? else {
        return Ok(None);
    };
    let found = shelves(&owned, agent)?;
    let Some(name) = found.first() else {
        return Ok(None);
    };
    let label = Label::every().find(|label| label.shelf(agent) == *name);
    let Some(label) = label.filter(|_| found.len() == 1) else {
        set_aside_shelves(&tools, &owned, agent)?;
        return Err("home_cache_unclear");
    };
    let cleared = match choice {
        HomeCaches::Keep => false,
        HomeCaches::ClearWhenRaised => label.raised(run),
        HomeCaches::ClearEveryLaunch => true,
    };
    if cleared {
        set_aside(&tools, &owned, name)?;
        return Ok(None);
    }
    let filled = filled(&tools, &owned, name, home);
    if filled.is_err() || rustix::fs::unlinkat(&owned, name.as_str(), AtFlags::REMOVEDIR).is_err() {
        set_aside(&tools, &owned, name)?;
    }
    filled.map(|()| Some(label))
}

/// Moves what a shelf holds into a home. When the second folder cannot move, the first is set
/// aside from the home, so a home never holds caches whose label is lost.
fn filled(tools: &OwnedFd, project: &OwnedFd, name: &str, home: &Path) -> Result<(), &'static str> {
    let shelf = existing_engine_folder(project, name)?.ok_or(UNMOVED)?;
    let home = rustix::fs::open(home, OPEN_FOLDER, Mode::empty()).map_err(|_| UNMOVED)?;
    let cache = movable(&shelf, CACHE)?;
    if cache {
        moved(&shelf, CACHE, &home, ".cache")?;
    }
    let npm = (|| {
        if !movable(&shelf, NPM)? {
            return Ok(());
        }
        match rustix::fs::mkdirat(&home, ".npm", Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(_) => return Err(UNMOVED),
        }
        moved(&shelf, NPM, &opened(&home, ".npm")?, "_cacache")
    })();
    if npm.is_err() && cache {
        set_aside(tools, &home, ".cache")?;
    }
    npm
}

/// Whether an entry is a real folder of this user, and, if it is, one that can be moved: a
/// folder shut against its owner is opened first, since macOS refuses to move it shut.
fn movable(parent: &OwnedFd, name: &str) -> Result<bool, &'static str> {
    let found = match rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(found) => found,
        Err(Errno::NOENT) => return Ok(false),
        Err(_) => return Err(UNMOVED),
    };
    if FileType::from_raw_mode(found.st_mode) != FileType::Directory
        || found.st_uid != rustix::process::geteuid().as_raw()
    {
        return Ok(false);
    }
    if u32::from(found.st_mode) & 0o700 != 0o700 {
        rustix::fs::chmodat(parent, name, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| UNMOVED)?;
    }
    Ok(true)
}

/// Opens a folder with no link followed.
fn opened(parent: &OwnedFd, name: &str) -> Result<OwnedFd, &'static str> {
    rustix::fs::openat(parent, name, OPEN_FOLDER, Mode::empty()).map_err(|_| UNMOVED)
}

/// Renames one carried folder, and refuses what landed unless it is a real folder.
fn moved(from: &OwnedFd, name: &str, to: &OwnedFd, new: &str) -> Result<(), &'static str> {
    rustix::fs::renameat(from, name, to, new).map_err(|_| UNMOVED)?;
    #[cfg(test)]
    tests::cut_point();
    match movable(to, new)? {
        true => Ok(()),
        false => {
            let _ = rustix::fs::unlinkat(to, new, AtFlags::empty());
            Err(UNMOVED)
        }
    }
}

#[cfg(test)]
mod tests;
