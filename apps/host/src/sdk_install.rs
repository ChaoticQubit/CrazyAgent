use kernel_processes::install::{
    self as kernel_install, InstallRecipe as Recipe, TEMPLATE_MISMATCH,
};
use kernel_security::exposure;
use sdk::Refusal;
use sdk::process::{self, InstallRecipe, InstallResult, InstallVerb, Installer, SystemManager};
use std::ffi::OsString;
use std::path::PathBuf;

const _: () = assert!(kernel_processes::run::OUTPUT_BYTES_MAX == exposure::OUTPUT_MAX);

/// An install call that reached no executor: the engine has none registered for plugins.
pub(crate) const INSTALLER_MISSING: &str = "install_installer_missing";

/// A recipe that is not the one the pins give.
const UNPINNED: &str = "installer_unpinned";

/// The npm flag every mapped npm install carries, so npm runs no package install script of
/// the package it fetches or of anything that package depends on.
pub(crate) const IGNORE_SCRIPTS: &str = "--ignore-scripts";

const NAME: u16 = 1;
const VERB: u16 = 1 << 1;
const VERSION: u16 = 1 << 2;
const TARGET: u16 = 1 << 3;
const PYTHON: u16 = 1 << 4;
const LOCK: u16 = 1 << 5;
const SHA256: u16 = 1 << 6;
const MANAGER: u16 = 1 << 7;
const ARGS: u16 = 1 << 8;
const FLAGS: u16 = 1 << 9;

/// What an executor ran for one recipe: the exit code, the output as read, and every
/// environment value the run set, which the output is redacted against. The output is one
/// stream as the kernel kept it, its last `run::OUTPUT_BYTES_MAX` bytes, never two streams
/// joined, so a cut can only sit at its front or its back.
pub(crate) struct Ran {
    pub(crate) code: u32,
    pub(crate) output: Vec<u8>,
    pub(crate) env: Vec<OsString>,
}

/// Runs one validated recipe with the engine's own paths and pins; it takes no path from
/// the call. Input: the recipe. Output: what ran, or the run's code.
pub(crate) type Executor = fn(&Recipe) -> Result<Ran, &'static str>;

/// Removes one tool the app installed, by its package. Output: what ran, or a code.
pub(crate) type Remover = fn(&str) -> Result<Ran, &'static str>;

/// The `process.install` provider: it maps a plugin's recipe onto the kernel recipe,
/// validates it, hands it to the engine's executor, and redacts and bounds the output
/// against the engine values its source gives. An npm install always runs with
/// `--ignore-scripts`, and a call that sends any flag of its own is refused. With no
/// executor registered every call is refused.
///
/// A recipe whose verb is remove names a package and nothing else, and goes to the remover.
pub struct InstallCaps {
    executor: Option<Executor>,
    remover: Option<Remover>,
    engine: fn() -> Vec<OsString>,
}

impl InstallCaps {
    /// The provider the engine registers: no executor, so every call fails closed.
    pub const UNREGISTERED: InstallCaps = InstallCaps {
        executor: None,
        remover: None,
        engine: engine_values,
    };

    /// The provider the host registers for `process.install`: it runs only the pinned
    /// recipes, through the pinned executor, with npm scripts off and a fixed environment.
    pub const HOST: InstallCaps = InstallCaps {
        executor: Some(pinned::pinned),
        remover: Some(pinned::removed),
        engine: host_values,
    };

    /// A provider over one executor whose output is redacted against no engine value, so
    /// no row depends on the process environment. Input: the executor. Output: the
    /// provider.
    #[cfg(test)]
    pub(crate) const fn with(executor: Executor) -> Self {
        Self::with_engine(executor, Vec::new)
    }

    /// A provider over one executor whose output is redacted against a fixed set of engine
    /// values instead of the process environment. Inputs: the executor and the set.
    /// Output: the provider.
    #[cfg(test)]
    pub(crate) const fn with_engine(executor: Executor, engine: fn() -> Vec<OsString>) -> Self {
        Self {
            executor: Some(executor),
            remover: None,
            engine,
        }
    }
}

impl process::Provide for InstallCaps {
    fn install(&self, _: &'static str, recipe: InstallRecipe) -> Result<InstallResult, Refusal> {
        let rejected = |code: &str| Refusal::Rejected {
            code: code.to_owned(),
        };
        let failed = |code: &str| Refusal::Failed {
            code: code.to_owned(),
        };
        if recipe.verb == Some(InstallVerb::Remove) {
            if given(&recipe) != NAME | VERB {
                return Err(rejected(TEMPLATE_MISMATCH));
            }
            let remover = self.remover.ok_or_else(|| failed(INSTALLER_MISSING))?;
            let ran = remover(&recipe.name).map_err(failed)?;
            return Ok(bounded(ran, &(self.engine)()));
        }
        let mapped = kernel_recipe(&recipe).map_err(rejected)?;
        scripts_off(&mapped);
        kernel_install::validate(&mapped).map_err(rejected)?;
        let executor = self.executor.ok_or_else(|| failed(INSTALLER_MISSING))?;
        let ran = executor(&mapped).map_err(failed)?;
        Ok(bounded(ran, &(self.engine)()))
    }
}

/// Checks the one npm rule of a mapped recipe before it can run: an npm install carries
/// `IGNORE_SCRIPTS` once and nothing else, and no other installer runs npm. The mapping
/// fixes that list itself, so a mapped npm recipe without it is a fault here and panics.
/// Input: the mapped recipe.
fn scripts_off(mapped: &Recipe) {
    if let Recipe::NpmGlobal { flags, .. } = mapped {
        assert!(
            flags.len() == 1 && flags[0].as_str() == IGNORE_SCRIPTS,
            "an npm install runs with --ignore-scripts only"
        );
    }
}

/// Maps a plugin's recipe onto the kernel recipe. Each installer uses an exact set of
/// fields: one it uses left unset, or one it does not use set, is
/// `install_template_mismatch`. A text or list counts as set when it is not empty. An npm
/// recipe with no version is the bare spec; an empty version is refused. No installer uses
/// the flag list, so an npm install runs the flags this mapping fixes and a call that sends
/// any flag is refused. A uv tool is named by package and version only: its Python and lock
/// are the app's pin, never the caller's, and a package with no pin is
/// `installer_unpinned`. Input: the recipe. Output: the kernel recipe, or the refusal code.
pub(crate) fn kernel_recipe(recipe: &InstallRecipe) -> Result<Recipe, &'static str> {
    let (used, needed) = fields(recipe.installer);
    let set = given(recipe);
    if set & !used != 0 || needed & !set != 0 {
        return Err(TEMPLATE_MISMATCH);
    }
    let text = |field: &Option<String>| field.clone().unwrap_or_default();
    let verb = match recipe.verb {
        Some(InstallVerb::Remove) => return Err(TEMPLATE_MISMATCH),
        Some(InstallVerb::Update) => kernel_install::Verb::Update,
        _ => kernel_install::Verb::Install,
    };
    let name = recipe.name.clone();
    Ok(match recipe.installer {
        Installer::UvRelease => Recipe::UvRelease {
            version: text(&recipe.version),
            target: text(&recipe.target),
            sha256: text(&recipe.sha256),
        },
        Installer::NodeArchive => Recipe::NodeArchive {
            version: text(&recipe.version),
            target: text(&recipe.target),
            sha256: text(&recipe.sha256),
        },
        Installer::PowershellArchive => Recipe::PowershellArchive {
            version: text(&recipe.version),
            target: text(&recipe.target),
            sha256: text(&recipe.sha256),
        },
        Installer::UvTool => {
            let pin = installers::tool_pin(&name).ok_or(UNPINNED)?;
            Recipe::UvTool {
                package: name,
                version: text(&recipe.version),
                python: pin.python.to_owned(),
                lock: pin.lock.to_owned(),
            }
        }
        Installer::BrewFormula => Recipe::BrewFormula { name, verb },
        Installer::BrewCask => Recipe::BrewCask { name, verb },
        Installer::NpmGlobal => {
            if recipe.version.as_deref() == Some("") {
                return Err(TEMPLATE_MISMATCH);
            }
            Recipe::NpmGlobal {
                package: name,
                version: text(&recipe.version),
                verb,
                flags: vec![IGNORE_SCRIPTS.to_owned()],
            }
        }
        Installer::Winget => Recipe::Winget {
            id: name,
            version: text(&recipe.version),
        },
        Installer::SystemPackage => Recipe::SystemPackage {
            manager: match recipe.manager {
                Some(SystemManager::Dnf) => kernel_install::SystemManager::Dnf,
                _ => kernel_install::SystemManager::AptGet,
            },
            package: name,
        },
        Installer::SelfUpdate => Recipe::SelfUpdate {
            program: name,
            args: recipe.args.clone(),
        },
    })
}

/// The fields one installer may set and the ones it must set. No installer may set the
/// flag list: npm's flags are fixed here. Input: the installer. Output: the two field sets.
fn fields(installer: Installer) -> (u16, u16) {
    match installer {
        Installer::UvRelease | Installer::NodeArchive | Installer::PowershellArchive => {
            let download = VERSION | TARGET | SHA256;
            (download, download)
        }
        Installer::UvTool => (NAME | VERSION, NAME | VERSION),
        Installer::BrewFormula | Installer::BrewCask => (NAME | VERB, NAME | VERB),
        Installer::NpmGlobal => (NAME | VERB | VERSION, NAME | VERB),
        Installer::Winget => (NAME | VERSION, NAME | VERSION),
        Installer::SystemPackage => (NAME | MANAGER, NAME | MANAGER),
        Installer::SelfUpdate => (NAME | ARGS, NAME | ARGS),
    }
}

fn given(recipe: &InstallRecipe) -> u16 {
    [
        (!recipe.name.is_empty(), NAME),
        (recipe.verb.is_some(), VERB),
        (recipe.version.is_some(), VERSION),
        (recipe.target.is_some(), TARGET),
        (recipe.python.is_some(), PYTHON),
        (recipe.lock.is_some(), LOCK),
        (recipe.sha256.is_some(), SHA256),
        (recipe.manager.is_some(), MANAGER),
        (!recipe.args.is_empty(), ARGS),
        (!recipe.flags.is_empty(), FLAGS),
    ]
    .into_iter()
    .filter(|(set, _)| *set)
    .fold(0, |mask, (_, bit)| mask | bit)
}

/// The values of the engine's own environment variables an agent may never see, such as
/// tokens and keys, which no install output may carry. Output: the values.
fn engine_values() -> Vec<OsString> {
    std::env::vars_os()
        .filter(|(name, _)| kernel_common::env_names::agent_env_refused(name))
        .map(|(_, value)| value)
        .collect()
}

/// What no install output of the host may carry: [`engine_values`], and the owner's home and the
/// setup folder, each also as the path its links lead to. Output: the values.
fn host_values() -> Vec<OsString> {
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = std::env::var_os(home).map(PathBuf::from);
    let setup = crate::layout::installed_layout().map(|layout| layout.setup().setup);
    let mut values = engine_values();
    for folder in home.into_iter().chain(setup) {
        values.extend(kernel_sandbox::paths::canonical(&folder).map(PathBuf::into_os_string));
        values.push(folder.into_os_string());
    }
    values
}

/// The ways programs write a value: as it is, and for one with backslashes, as a path of Windows
/// has, also with each of them doubled and with forward slashes. Input: the value. Output: them.
fn spellings(value: &[u8]) -> Vec<Vec<u8>> {
    let mut all = vec![value.to_vec()];
    if value.contains(&b'\\') {
        let with = |slash: &[u8]| {
            value
                .split(|byte| *byte == b'\\')
                .collect::<Vec<_>>()
                .join(slash)
        };
        all.extend([with(br"\\"), with(b"/")]);
    }
    all
}

/// The output a plugin sees: at most `exposure::OUTPUT_MAX` bytes read, every run value and
/// engine value redacted in each of its [`spellings`], then cut to `exposure::OUTPUT_MAX`
/// again, since a redaction can grow it. A full kept tail may have lost its front and any output
/// its back, so the part of a value either cut left is redacted too. Inputs: what ran and the
/// engine values. Output: the result.
pub(crate) fn bounded(ran: Ran, engine: &[OsString]) -> InstallResult {
    let read = &ran.output[..ran.output.len().min(exposure::OUTPUT_MAX)];
    let values: Vec<Vec<u8>> = ran
        .env
        .iter()
        .chain(engine)
        .flat_map(|value| spellings(value.as_encoded_bytes()))
        .collect();
    let values: Vec<&[u8]> = values.iter().map(Vec::as_slice).collect();
    let front = ran.output.len() >= exposure::OUTPUT_MAX;
    let mut output = exposure::redact_edges(read, &[], &values, front, true);
    output.truncate(exposure::OUTPUT_MAX);
    assert!(output.len() <= exposure::OUTPUT_MAX);
    InstallResult {
        code: ran.code,
        output,
    }
}

mod archive;
mod context_mode;
pub mod drain;
mod manifests;
#[cfg(unix)]
mod native;
mod pinned;
pub mod programs;
mod running;
#[cfg(unix)]
pub(crate) mod uv_tool;
#[cfg(any(windows, all(test, not(target_os = "linux"))))]
mod windows;

#[cfg(unix)]
use native::HOST_TARGET;
#[cfg(windows)]
use windows::HOST_TARGET;

#[cfg(any(unix, windows_agents))]
pub(crate) use running::lock_within;
pub use running::{Counted, Installs};
pub(crate) use running::{HOST_STOPPING, STOP_LAPSED, Task};

#[cfg(test)]
mod tests;
