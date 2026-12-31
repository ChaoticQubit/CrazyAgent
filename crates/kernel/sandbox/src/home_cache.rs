use crate::tool_cache::{
    OPEN_FOLDER, digest, engine_folder, existing_engine_folder, existing_tools, names, set_aside,
};
use rustix::fs::{AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::path::Path;

/// What every shelf's name starts with; no tool cache key does.
const SHELF: &str = "home-";
/// The two folders carried, as the shelf names them.
const CACHE: &str = "cache";
const NPM: &str = "npm";
/// The file of a shelf that says what the runs that filled it had.
const NOTE: &str = "note";
const NOTE_BYTES_MAX: usize = 256 * 1024;
const AGENT_DIGEST: usize = 16;
const UNMOVED: &str = "home_cache_unmoved";
const UNCLEAR: &str = "home_cache_unclear";

/// What becomes of a shelf at a run's start, as the caller decides from its note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The run may have it.
    Take,
    /// It waits for a later run.
    Leave,
    /// It is set aside.
    Clear,
}

/// What the names of one agent's shelves start with.
fn prefix(agent: &str) -> String {
    format!("{SHELF}{}-", digest(agent, AGENT_DIGEST))
}

/// The name of the shelf an agent's runs on one account fill.
fn shelf(agent: &str, account: u64) -> String {
    format!("{}{account}", prefix(agent))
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
        let cleared = existing_engine_folder(&tools, &name).and_then(|project| match project {
            Some(project) => set_aside_others(&tools, &project, &kept),
            None => Ok(()),
        });
        ended = cleared.and(ended);
    }
    ended
}

/// Sets aside, in one project, the shelves whose names start with none of those kept.
fn set_aside_others(
    tools: &OwnedFd,
    project: &OwnedFd,
    kept: &[String],
) -> Result<(), &'static str> {
    let mut ended = Ok(());
    for shelf in names(project)? {
        if shelf.starts_with(SHELF) && !kept.iter().any(|one| shelf.starts_with(one)) {
            ended = set_aside(tools, project, &shelf).and(ended);
        }
    }
    ended
}

/// Moves an agent home's `.cache` and `.npm/_cacache` to a new shelf, each only when it and
/// its parents are real folders of this user. The note is on the shelf before anything else
/// is. A shelf of the same account still there is set aside first; those of others stay. The
/// caller holds the agents lock, and every process of the run has ended. Inputs: the engine
/// runtime folder, the project as [`project_folder`](crate::tool_cache::project_folder) names
/// it, the agent and the number of the account its run had, what the runs that filled the
/// caches had, as [`move_in`] gives it back, and the home. Output: Ok, else a code; a shelf
/// left then has its note.
pub fn move_out(
    runtime: &Path,
    project: &str,
    (agent, account): (&str, u64),
    note: &str,
    home: &Path,
) -> Result<(), &'static str> {
    if note.len() > NOTE_BYTES_MAX {
        return Err("home_cache_note_too_long");
    }
    let base = rustix::fs::open(runtime, OPEN_FOLDER, Mode::empty()).map_err(|_| UNMOVED)?;
    let tools = engine_folder(&base, crate::tool_cache::FOLDER)?;
    let owned = engine_folder(&tools, &digest(project, 32))?;
    let name = shelf(agent, account);
    set_aside(&tools, &owned, &name)?;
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
    let shelf = engine_folder(&owned, &name)?;
    let moved = (|| {
        noted(&shelf, note)?;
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

/// Moves one of an agent's shelves into its new home: the first the caller lets this run have,
/// that of the run's account before any other. Every shelf the caller clears is set aside. A
/// note that cannot be read sets all of them aside and gives the run none. The caller holds the
/// agents lock, and the run's program has not started. Inputs: the engine runtime folder, the
/// project, the agent and the number of its account, the new home and what decides from a note.
/// Output: the note of the caches now in the home, none when it got none, or the code of what
/// was unclear or failed, on which the home may hold caches nobody may carry on.
pub fn move_in(
    runtime: &Path,
    project: &str,
    (agent, account): (&str, u64),
    home: &Path,
    judge: impl Fn(&str) -> Verdict,
) -> Result<Option<String>, &'static str> {
    let Some(tools) = existing_tools(runtime)? else {
        return Ok(None);
    };
    let Some(owned) = existing_engine_folder(&tools, &digest(project, 32))? else {
        return Ok(None);
    };
    let own = shelf(agent, account);
    let mut found = shelves(&owned, agent)?;
    found.sort_by_key(|name| (*name != own, name.clone()));
    let noted = |name: &String| {
        let shelf = existing_engine_folder(&owned, name)?;
        read(&shelf.ok_or(UNCLEAR)?)
    };
    let Ok(notes) = found.iter().map(noted).collect::<Result<Vec<_>, _>>() else {
        set_aside_shelves(&tools, &owned, agent)?;
        return Err(UNCLEAR);
    };
    let mut taken = None;
    for (name, note) in found.iter().zip(notes) {
        match judge(&note) {
            Verdict::Take if taken.is_none() => taken = Some((name, note)),
            Verdict::Take | Verdict::Leave => {}
            Verdict::Clear => set_aside(&tools, &owned, name)?,
        }
    }
    let Some((name, note)) = taken else {
        return Ok(None);
    };
    let filled = filled(&tools, &owned, name, home);
    set_aside(&tools, &owned, name)?;
    filled.map(|()| Some(note))
}

/// Writes a new shelf's note.
fn noted(shelf: &OwnedFd, note: &str) -> Result<(), &'static str> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let file = rustix::fs::openat(shelf, NOTE, flags, Mode::from_raw_mode(0o600));
    let mut file = std::fs::File::from(file.map_err(|_| UNMOVED)?);
    file.write_all(note.as_bytes()).map_err(|_| UNMOVED)
}

/// Reads a shelf's note, a regular file of bounded length that is text.
fn read(shelf: &OwnedFd) -> Result<String, &'static str> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = rustix::fs::openat(shelf, NOTE, flags, Mode::empty()).map_err(|_| UNCLEAR)?;
    let file = std::fs::File::from(file);
    if !file.metadata().is_ok_and(|found| found.is_file()) {
        return Err(UNCLEAR);
    }
    let mut note = String::new();
    file.take(NOTE_BYTES_MAX as u64 + 1)
        .read_to_string(&mut note)
        .map_err(|_| UNCLEAR)?;
    match note.len() <= NOTE_BYTES_MAX {
        true => Ok(note),
        false => Err(UNCLEAR),
    }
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
