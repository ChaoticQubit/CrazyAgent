use std::path::{Path, PathBuf};

use kernel_processes::finding::{self, FindingSeed, Places};
use sdk::Refusal;
use sdk::generated::programs::{Pin, Program, Provide};

use crate::layout::{self, HostLayout};

#[cfg(all(test, unix))]
mod tests;

/// The program names a plugin may ask for.
pub const PROGRAMS: [&str; 7] = [
    "claude", "codex", "node", "uv", "git", "graphify", "headroom",
];

/// A name the host does not search for.
pub const UNKNOWN: &str = "programs_unknown";

/// The most files one search answers, and the most bytes of a version.
const FOUND_MAX: usize = 16;
const VERSION_BYTES_MAX: usize = 64;
const PATH_BYTES_MAX: usize = 1024;

/// Reads a program's version without blocking; none while unknown.
type VersionOf = fn(&Path, FindingSeed) -> Option<String>;

/// The `programs` provider: the files of an allowed program name in the folders it was
/// given, each passing the same checks as a file the host would start.
pub struct Programs {
    places: Places,
    seed: FindingSeed,
    folders: Vec<PathBuf>,
    version: VersionOf,
}

fn probed(program: &Path, seed: FindingSeed) -> Option<String> {
    finding::probe::version(program, || seed)
}

impl Programs {
    /// The search for one program. A tool the app installs with uv is looked for only
    /// where the app links it, so a copy the owner installed is never listed or run.
    pub(crate) fn of(layout: &HostLayout, program: &str) -> Self {
        let seed = layout::host_finding_seed(layout);
        let places = Places::from_environment(Some(layout.state_root()), seed.clone());
        if installers::TOOL_PINS.iter().any(|pin| pin.id == program) {
            #[cfg(unix)]
            let own = vec![layout.setup().setup.join(super::uv_tool::PROGRAMS_FOLDER)];
            #[cfg(not(unix))]
            let own = Vec::new();
            return Self::over(places, seed, own, probed);
        }
        Self::over_app_folders(layout, places)
    }

    /// The search over the app's own install folders, then every folder of `places`.
    /// Inputs: the layout and the places. Output: the provider.
    pub(crate) fn over_app_folders(layout: &HostLayout, places: Places) -> Self {
        let seed = layout::host_finding_seed(layout);
        #[cfg(unix)]
        let mut folders = {
            let setup = layout.setup();
            vec![setup.prefix.join("bin"), setup.node.join("bin"), setup.uv]
        };
        #[cfg(not(unix))]
        let mut folders: Vec<PathBuf> = Vec::new();
        folders.extend(places.folders().iter().cloned());
        Self::over(places, seed, folders, probed)
    }

    /// A search over exactly these folders. Inputs: the places that judge each file, the
    /// seed version probes run with, the folders in order and the version reader. Output:
    /// the provider.
    pub(crate) fn over(
        places: Places,
        seed: FindingSeed,
        folders: Vec<PathBuf>,
        version: VersionOf,
    ) -> Self {
        Self {
            places,
            seed,
            folders,
            version,
        }
    }

    /// The files of a program name the folders hold, in folder order, each with how the
    /// host would start it. Input: the name. Output: at most [`FOUND_MAX`], each path once.
    pub(crate) fn resolved(&self, program: &str) -> Vec<(String, finding::Resolved)> {
        let mut found: Vec<(String, finding::Resolved)> = Vec::new();
        for folder in &self.folders {
            if found.len() == FOUND_MAX {
                break;
            }
            let file = folder.join(program);
            let Ok(resolved) = finding::resolve_entry(&file, &self.places) else {
                continue;
            };
            let Some(path) = file.to_str().filter(|path| path.len() <= PATH_BYTES_MAX) else {
                continue;
            };
            if found.iter().any(|(one, _)| one == path) {
                continue;
            }
            found.push((path.to_owned(), resolved));
        }
        assert!(found.len() <= FOUND_MAX);
        found
    }

    fn search(&self, program: &str) -> Vec<Program> {
        self.resolved(program)
            .into_iter()
            .map(|(path, resolved)| Program {
                path,
                version: (self.version)(&resolved.program, self.seed.clone())
                    .filter(|version| version.len() <= VERSION_BYTES_MAX),
            })
            .collect()
    }
}

/// The `programs` provider of a running host: the harness prefix and the pinned tools
/// first, then every folder program finding looks in, built again for each call so a
/// program installed since the start is found.
pub struct HostPrograms(HostLayout);

impl HostPrograms {
    /// The provider over a host's layout. Input: the layout. Output: the provider.
    pub(crate) fn new(layout: HostLayout) -> Self {
        Self(layout)
    }
}

/// The release the app would install for a tool on this computer: none for a program the
/// app does not install and on a target with no pin. A uv tool has no archive, so its hash
/// is empty: its lock names each wheel's.
fn pinned(program: &str) -> Option<Pin> {
    #[cfg(unix)]
    {
        use kernel_processes::install::{InstallRecipe, Verb};
        let tool = installers::installer(program).ok()?;
        match installers::recipe(tool, Verb::Install, super::native::HOST_TARGET).ok()? {
            InstallRecipe::UvRelease {
                version,
                target,
                sha256,
            }
            | InstallRecipe::NodeArchive {
                version,
                target,
                sha256,
            } => Some(Pin {
                version,
                target,
                sha256,
            }),
            InstallRecipe::UvTool { version, .. } => Some(Pin {
                version,
                target: super::native::HOST_TARGET.to_owned(),
                sha256: String::new(),
            }),
            _ => None,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = program;
        None
    }
}

fn known(program: &str) -> Result<(), Refusal> {
    if PROGRAMS.contains(&program) {
        Ok(())
    } else {
        Err(Refusal::Rejected {
            code: UNKNOWN.to_owned(),
        })
    }
}

impl Provide for HostPrograms {
    fn pin(&self, _: &'static str, program: String) -> Result<Option<Pin>, Refusal> {
        known(&program)?;
        Ok(pinned(&program))
    }

    fn find(&self, caller: &'static str, program: String) -> Result<Vec<Program>, Refusal> {
        Programs::of(&self.0, &program).find(caller, program)
    }
}

impl Provide for Programs {
    fn pin(&self, _: &'static str, program: String) -> Result<Option<Pin>, Refusal> {
        known(&program)?;
        Ok(pinned(&program))
    }

    fn find(&self, _: &'static str, program: String) -> Result<Vec<Program>, Refusal> {
        known(&program)?;
        Ok(self.search(&program))
    }
}
