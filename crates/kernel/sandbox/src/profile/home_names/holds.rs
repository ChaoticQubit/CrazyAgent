use super::*;
use crate::error::{SandboxError, invalid};
use crate::profile::ProjectSandbox;
use crate::toolchains::CacheLink;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// What the Linux call supervisor holds in an agent home, the names the Seatbelt profile denies
/// there: `entries` by name, `trees` with everything in them, and `openings`, what a tree leaves
/// free. The folder of every entry and tree is there. The trees outside the home are the owner's
/// crate caches its cargo links lead to, whose files' modes and times Landlock leaves free.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct HomeHolds {
    pub(crate) entries: Vec<PathBuf>,
    pub(crate) trees: Vec<PathBuf>,
    pub(crate) openings: Vec<PathBuf>,
}

impl HomeHolds {
    /// Holds one name of a home, or, where a folder above it is not there, the first such folder
    /// whole. A link `links` gives for the name, spelled as it is there, is held as the link it is
    /// and what it leads to whole. Inputs: the home, the name relative to it, whether everything in
    /// it is held and the links the launch made. Output: done, or `Invalid` when something else
    /// than a folder holds the name of a folder above it, or another link holds the name, whose
    /// target nothing would hold.
    fn add(
        &mut self,
        home: &Path,
        name: &str,
        whole: bool,
        links: &[CacheLink],
    ) -> Result<(), SandboxError> {
        let mut path = home.to_path_buf();
        let mut parts = name.split('/').peekable();
        let mut missing = false;
        while let Some(part) = parts.next() {
            path.push(part);
            let there = std::fs::symlink_metadata(&path);
            if parts.peek().is_none() {
                match there {
                    Ok(there) if there.is_symlink() => {
                        let to = std::fs::read_link(&path)?;
                        let own = links.iter().find(|link| {
                            link.name == name && link.target.as_os_str() == to.as_os_str()
                        });
                        if own.is_none() {
                            return Err(invalid("a held name of the agent home is a link"));
                        }
                        self.hold(to, true);
                        break;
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
        self.hold(path, whole || missing);
        Ok(())
    }

    /// Holds one path once. Inputs: the path and whether everything in it is held.
    fn hold(&mut self, path: PathBuf, whole: bool) {
        assert!(path.is_absolute());
        let kept = if whole {
            &mut self.trees
        } else {
            &mut self.entries
        };
        if !kept.contains(&path) {
            kept.push(path);
        }
    }
}

impl ProjectSandbox {
    /// What the agent of this sandbox may not change in its home, as the files of it are now: what
    /// its harness, its shells and its tools read at the next launch as instructions, skills,
    /// settings or start files, less codex's own skills. A home the owner keeps for their own tools
    /// ([`ProjectSandbox::keep_owner_config`]) leaves the tools' config free. Output: the names to
    /// hold, or `Invalid` when one is a link the launch did not make
    /// ([`ProjectSandbox::keep_cache_links`]) or a folder it lies in is a link or a file.
    pub(crate) fn home_holds(&self) -> Result<HomeHolds, SandboxError> {
        let (hooks, home) = (self.hooks, self.agent_home.as_path());
        let mut holds = HomeHolds::default();
        for name in launch_folders(hooks).into_iter().chain([SKILLS]) {
            holds.add(home, name, true, &[])?;
        }
        if !self.owner_config {
            for name in AGENT_CONFIG {
                holds.add(home, name, true, &[])?;
            }
        }
        for name in launch_files(hooks).iter().chain(hooks.sh_startup) {
            holds.add(home, name, false, &[])?;
        }
        for name in hooks.zsh_startup {
            holds.add(home, name, false, &[])?;
            holds.add(home, &format!("{name}{}", hooks.zsh_compiled), false, &[])?;
        }
        let pinned = (hooks.pinned_entries)();
        let links = &self.cache_links;
        assert!(links.iter().all(|link| pinned.contains(&link.name)));
        for name in &pinned {
            holds.add(home, name, false, links)?;
        }
        let trees = &holds.trees;
        holds.entries.retain(|entry| !trees.contains(entry));
        holds
            .openings
            .push(home.join(SKILLS).join(hooks.codex_system_skills));
        Ok(holds)
    }
}
