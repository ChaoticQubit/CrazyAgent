use super::*;
use crate::error::{SandboxError, invalid};
use crate::profile::ProjectSandbox;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// What the Linux call supervisor holds in an agent home, the names the Seatbelt profile denies
/// there: `entries` by name, `trees` with everything in them, and `openings`, what a tree leaves
/// free. The folder of every entry and tree is there.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct HomeHolds {
    pub(crate) entries: Vec<PathBuf>,
    pub(crate) trees: Vec<PathBuf>,
    pub(crate) openings: Vec<PathBuf>,
}

impl HomeHolds {
    /// Holds one name of a home, or, where a folder above it is not there, the first such folder
    /// whole. Inputs: the home, the name relative to it and whether everything in it is held.
    /// Output: done, or `Invalid` when something else than a folder holds the name of a folder
    /// above it, or a link holds the name, whose target nothing would hold.
    fn add(&mut self, home: &Path, name: &str, whole: bool) -> Result<(), SandboxError> {
        let mut path = home.to_path_buf();
        let mut parts = name.split('/').peekable();
        let mut missing = false;
        while let Some(part) = parts.next() {
            path.push(part);
            let there = std::fs::symlink_metadata(&path);
            if parts.peek().is_none() {
                match there {
                    Ok(there) if there.is_symlink() => {
                        return Err(invalid("a held name of the agent home is a link"));
                    }
                    Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
                    Ok(_) | Err(_) => break,
                }
            }
            match there {
                Ok(there) if there.is_dir() => {}
                Ok(_) => return Err(invalid("a folder of the agent home is something else")),
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    missing = true;
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
        assert!(path.starts_with(home) && path != home);
        let kept = if whole || missing {
            &mut self.trees
        } else {
            &mut self.entries
        };
        if !kept.contains(&path) {
            kept.push(path);
        }
        Ok(())
    }
}

impl ProjectSandbox {
    /// What the agent of this sandbox may not change in its home, as the files of it are now: what
    /// its harness, its shells and its tools read at the next launch as instructions, skills,
    /// settings or start files, less codex's own skills. A home the owner keeps for their own tools
    /// ([`ProjectSandbox::keep_owner_config`]) leaves the tools' config free. Output: the names to
    /// hold, or `Invalid` when one is a link or a folder it lies in is a link or a file.
    pub(crate) fn home_holds(&self) -> Result<HomeHolds, SandboxError> {
        let (hooks, home) = (self.hooks, self.agent_home.as_path());
        let mut holds = HomeHolds::default();
        for name in launch_folders(hooks).into_iter().chain([SKILLS]) {
            holds.add(home, name, true)?;
        }
        if !self.owner_config {
            for name in AGENT_CONFIG {
                holds.add(home, name, true)?;
            }
        }
        for name in launch_files(hooks).iter().chain(hooks.sh_startup) {
            holds.add(home, name, false)?;
        }
        for name in hooks.zsh_startup {
            holds.add(home, name, false)?;
            holds.add(home, &format!("{name}{}", hooks.zsh_compiled), false)?;
        }
        for name in (hooks.pinned_entries)() {
            holds.add(home, &name, false)?;
        }
        let trees = &holds.trees;
        holds.entries.retain(|entry| !trees.contains(entry));
        holds
            .openings
            .push(home.join(SKILLS).join(hooks.codex_system_skills));
        Ok(holds)
    }
}
