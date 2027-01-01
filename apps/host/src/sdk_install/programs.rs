use std::path::{Path, PathBuf};

use kernel_processes::finding::{self, FindingSeed, Places};
use sdk::Refusal;
use sdk::generated::programs::{Pin, Program, Provide};

use super::HOST_TARGET;
use crate::layout::{self, HostLayout};
use crate::sdk_exec::{resolve_in, resolve_program};

#[cfg(all(test, unix))]
mod tests;

/// The program names a plugin may ask for.
pub const PROGRAMS: [&str; 9] = [
    "claude",
    "codex",
    "node",
    "uv",
    "git",
    "graphify",
    "headroom",
    installers::CONTEXT_MODE.id,
    POWERSHELL,
];

/// The id of PowerShell 7, which only Windows has.
pub const POWERSHELL: &str = "powershell";

/// The tools the installs start only the app's own copy of.
const OWN_ONLY: [&str; 2] = ["uv", "node"];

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
    folders: Vec<(PathBuf, VersionOf)>,
}

/// One file of a program name: its path, how the host would start it and how its version is
/// read.
struct Found {
    path: String,
    resolved: finding::Resolved,
    version: VersionOf,
}

fn probed(program: &Path, seed: FindingSeed) -> Option<String> {
    finding::probe::version(program, || seed)
}

/// The version an install wrote beside a program in one of the app's own folders, never what the
/// program says of itself.
#[cfg(windows)]
fn noted(program: &Path, _: FindingSeed) -> Option<String> {
    super::windows::written_version(program)
}

/// The version of a program in one of [`own_folders`]; on Windows it is read from what the
/// install wrote beside it, or else from the file, and no program is started.
fn own_version(program: &Path, seed: FindingSeed) -> Option<String> {
    #[cfg(windows)]
    {
        let _ = seed;
        super::windows::written_version(program).or_else(|| {
            let plain = kernel_sandbox::paths::one_spelling(program.to_path_buf());
            let [major, minor, patch, _] = crazyagent_win_sandbox::file_version(&plain).ok()?;
            Some(format!("{major}.{minor}.{patch}"))
        })
    }
    #[cfg(not(windows))]
    {
        probed(program, seed)
    }
}

/// Where the app keeps its own copy of a tool it only ever runs itself. The installs start no
/// other uv or Node, so a copy the owner installed is never listed as the one they need.
/// PowerShell 7 is also taken from the computer's own folder for programs, never from `PATH`.
/// Inputs: the layout and the program. Output: the folders, or none for a program that is
/// looked for on the whole computer.
fn own_folders(layout: &HostLayout, program: &str) -> Option<Vec<PathBuf>> {
    let linked = installers::TOOL_PINS.iter().any(|pin| pin.id == program);
    if !linked && !OWN_ONLY.contains(&program) && program != POWERSHELL {
        return None;
    }
    #[cfg(unix)]
    {
        let setup = layout.setup();
        Some(vec![match program {
            "uv" => setup.uv,
            "node" => setup.node.join("bin"),
            POWERSHELL => return Some(Vec::new()),
            _ => setup.setup.join(super::uv_tool::PROGRAMS_FOLDER),
        }])
    }
    #[cfg(windows)]
    {
        use super::windows::{powershell_folders, standing, tool_folder};
        let setup = layout.setup().setup;
        Some(match program {
            "uv" => vec![standing(&setup, layout::UV_FOLDER)],
            "node" => vec![standing(&setup, layout::NODE_FOLDER)],
            POWERSHELL => {
                let programs = crazyagent_win_sandbox::program_files().ok();
                powershell_folders(&setup, programs, |program| {
                    crazyagent_win_sandbox::file_version(program).ok()
                })
            }
            _ => tool_folder(&setup, program).into_iter().collect(),
        })
    }
}

/// The PowerShell 7 agents are started with: the app's own, or else the one in the computer's
/// own folder for programs when it is at least 7.4, each only when nobody else can change it.
/// Input: the layout. Output: the program's full path, or none, as on macOS and Linux.
pub(crate) fn powershell(layout: &HostLayout) -> Option<PathBuf> {
    let found = Programs::of(layout, POWERSHELL).resolved(POWERSHELL);
    found.into_iter().next().map(|(path, _)| path.into())
}

impl Programs {
    /// The search for one program, only in [`own_folders`] for a tool that has them.
    pub(crate) fn of(layout: &HostLayout, program: &str) -> Self {
        let seed = layout::host_finding_seed(layout);
        let places = crate::search_places::places(layout);
        if let Some(own) = own_folders(layout, program) {
            return Self::over(places, seed, own, own_version);
        }
        Self::over_app_folders(layout, places)
    }

    /// The search over the app's own install folders, then every folder of `places`.
    /// Inputs: the layout and the places. Output: the provider.
    pub(crate) fn over_app_folders(layout: &HostLayout, places: Places) -> Self {
        let seed = layout::host_finding_seed(layout);
        #[cfg(unix)]
        let (own, version) = {
            let setup = layout.setup();
            let own = vec![setup.prefix.join("bin"), setup.node.join("bin"), setup.uv];
            (own, probed as VersionOf)
        };
        #[cfg(windows)]
        let (own, version) = {
            let setup = layout.setup().setup;
            let own = super::windows::cli_folders(&setup, HOST_TARGET);
            (own, noted as VersionOf)
        };
        let others = places.folders().iter().cloned();
        let folders = own
            .into_iter()
            .map(|folder| (folder, version))
            .chain(others.map(|folder| (folder, probed as VersionOf)))
            .collect();
        Self::over_each(places, seed, folders)
    }

    /// The search for the owner's own copy of a tool in [`OWN_ONLY`]: the folders of the
    /// places outside the app's, reading no version, so the copy is never run.
    fn of_owner(layout: &HostLayout, places: Places, seed: FindingSeed) -> Self {
        let own: Vec<PathBuf> = OWN_ONLY
            .iter()
            .filter_map(|program| own_folders(layout, program))
            .flatten()
            .collect();
        let folders = places
            .folders()
            .iter()
            .filter(|folder| !own.contains(folder))
            .cloned()
            .collect();
        Self::over(places, seed, folders, |_, _| None)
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
        let folders = folders.into_iter().map(|folder| (folder, version));
        Self::over_each(places, seed, folders.collect())
    }

    /// As [`Self::over`], with a version reader for the files of each folder.
    fn over_each(places: Places, seed: FindingSeed, folders: Vec<(PathBuf, VersionOf)>) -> Self {
        Self {
            places,
            seed,
            folders,
        }
    }

    /// The files of a program name the folders hold, in folder order, each with how the
    /// host would start it. Input: the name. Output: at most [`FOUND_MAX`], each path once.
    pub(crate) fn resolved(&self, program: &str) -> Vec<(String, finding::Resolved)> {
        let found = self.found(program).into_iter();
        found.map(|one| (one.path, one.resolved)).collect()
    }

    fn found(&self, program: &str) -> Vec<Found> {
        let file = if program == POWERSHELL {
            "pwsh"
        } else {
            program
        };
        let mut found: Vec<Found> = Vec::new();
        for (folder, version) in &self.folders {
            if found.len() == FOUND_MAX {
                break;
            }
            let Ok(resolved) = resolve_in(folder, file, &self.places, cfg!(windows)) else {
                continue;
            };
            let Some(path) = resolved
                .entry
                .to_str()
                .filter(|path| path.len() <= PATH_BYTES_MAX)
            else {
                continue;
            };
            if found.iter().any(|one| one.path == path) {
                continue;
            }
            found.push(Found {
                path: path.to_owned(),
                resolved,
                version: *version,
            });
        }
        assert!(found.len() <= FOUND_MAX);
        found
    }

    /// Whether a folder holds a file of the name that is passed over because someone else
    /// could replace it. Input: the name. Output: the answer.
    #[cfg(unix)]
    pub(crate) fn replaceable(&self, program: &str) -> bool {
        self.folders.iter().any(|(folder, _)| {
            resolve_in(folder, program, &self.places, cfg!(windows))
                .is_err_and(|missing| crate::start_checks::replaceable(&missing))
        })
    }

    fn search(&self, program: &str) -> Vec<Program> {
        self.found(program)
            .into_iter()
            .map(|one| Program {
                version: (one.version)(&one.resolved.program, self.seed.clone())
                    .filter(|version| version.len() <= VERSION_BYTES_MAX),
                path: one.path,
            })
            .collect()
    }
}

/// The app's own context-mode, when the installed one still passes the checks of its install.
/// It is a script Node runs, so it is not looked for among the programs a host can start.
fn own_context_mode(layout: &HostLayout) -> Vec<Program> {
    let pin = &installers::CONTEXT_MODE;
    let found = super::context_mode::installed(&layout.setup(), pin);
    let path = found.as_deref().and_then(Path::to_str);
    path.filter(|path| path.len() <= PATH_BYTES_MAX)
        .map(|path| Program {
            path: path.to_owned(),
            version: Some(pin.version.to_owned()),
        })
        .into_iter()
        .collect()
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
/// is empty: its lock names each wheel's. So is context-mode's, whose pin names two others.
fn pinned(program: &str) -> Option<Pin> {
    use kernel_processes::install::{InstallRecipe, Verb};
    let tool = installers::installer(program).ok()?;
    match installers::recipe(tool, Verb::Install, HOST_TARGET).ok()? {
        InstallRecipe::UvRelease {
            version,
            target,
            sha256,
        }
        | InstallRecipe::NodeArchive {
            version,
            target,
            sha256,
        }
        | InstallRecipe::PowershellArchive {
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
            target: HOST_TARGET.to_owned(),
            sha256: String::new(),
        }),
        InstallRecipe::NpmGlobal {
            package, version, ..
        } if package == installers::CONTEXT_MODE.package => Some(Pin {
            version,
            target: HOST_TARGET.to_owned(),
            sha256: String::new(),
        }),
        _ => None,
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
    fn elsewhere(&self, caller: &'static str, program: String) -> Result<Option<String>, Refusal> {
        let seed = layout::host_finding_seed(&self.0);
        let places = crate::search_places::places(&self.0);
        Programs::of_owner(&self.0, places, seed).elsewhere(caller, program)
    }

    fn refused(&self, caller: &'static str, program: String) -> Result<Option<String>, Refusal> {
        Programs::of(&self.0, &program).refused(caller, program)
    }

    fn pin(&self, _: &'static str, program: String) -> Result<Option<Pin>, Refusal> {
        known(&program)?;
        let of_computer = program == POWERSHELL
            && powershell(&self.0).is_some_and(|found| !found.starts_with(self.0.state_root()));
        Ok(pinned(&program).filter(|_| !of_computer))
    }

    fn find(&self, caller: &'static str, program: String) -> Result<Vec<Program>, Refusal> {
        if program == installers::CONTEXT_MODE.id {
            return Ok(own_context_mode(&self.0));
        }
        Programs::of(&self.0, &program).find(caller, program)
    }
}

impl Provide for Programs {
    fn elsewhere(&self, _: &'static str, program: String) -> Result<Option<String>, Refusal> {
        known(&program)?;
        if !OWN_ONLY.contains(&program.as_str()) {
            return Ok(None);
        }
        Ok(self.search(&program).into_iter().next().map(|one| one.path))
    }

    fn refused(&self, _: &'static str, program: String) -> Result<Option<String>, Refusal> {
        known(&program)?;
        let passed_over = resolve_program(&program, &self.places).err();
        Ok(passed_over
            .as_ref()
            .and_then(crate::start_checks::open_part)
            .and_then(Path::to_str)
            .filter(|part| part.len() <= PATH_BYTES_MAX)
            .map(str::to_owned))
    }

    fn pin(&self, _: &'static str, program: String) -> Result<Option<Pin>, Refusal> {
        known(&program)?;
        Ok(pinned(&program))
    }

    fn find(&self, _: &'static str, program: String) -> Result<Vec<Program>, Refusal> {
        known(&program)?;
        Ok(self.search(&program))
    }
}
