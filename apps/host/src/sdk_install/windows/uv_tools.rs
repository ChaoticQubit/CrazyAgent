use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind, Read};
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::time::Duration;
use std::{fs, iter};

use installers::{TOOL_PINS, ToolPin};
use kernel_processes::install::{self as kernel_install, InstallPaths, InstallResult, Step};
use kernel_sandbox::paths::canonical;
use kernel_sandbox::python_tool::python_folder;
use kernel_storage::folder::Below;

use super::{
    ASIDE, Failed, STAGING, VERSION_FILE, cleared, filled, home_env, moved, remove, runs, standing,
};
use crate::layout::{SetupFolders, UV_FOLDER};
use crate::sdk_install::archive::{OUT, STORE, contained};
use crate::sdk_install::pinned::said;
use crate::sdk_install::{Ran, Recipe};

const UV_MISSING: &str = "install_uv_missing";
const TOOL_MISSING: &str = "install_tool_missing";

/// The longest one run of uv may take.
#[cfg(windows)]
pub(in crate::sdk_install) const UV_LIMIT: Duration = Duration::from_secs(15 * 60);

/// The longest the three runs of uv in one install may take together.
#[cfg(windows)]
pub(in crate::sdk_install) const TOOL_LONGEST: Duration = UV_LIMIT.saturating_mul(3);

const UV: &str = if cfg!(windows) { "uv.exe" } else { "uv" };
const PYTHON: &str = "python.exe";

/// The leaf in the setup folder of the Pythons uv downloads, which outlives uv's own folder.
const PYTHONS: &str = "python";

/// The leaf of uv's cache in the install home.
const CACHE: &str = "uv-cache";

/// The leaves in a tool's folder of its environment and of the lock it was made from.
const VENV: &str = "venv";
const LOCK_FILE: &str = "requirements.txt";

/// The leaf in an environment of its programs, and the file that names its Python.
const SCRIPTS: &str = "Scripts";
const SETTINGS: &str = "pyvenv.cfg";

/// The leaf in the staging folder of the environment that only tells which Python uv takes.
const ASKED: &str = "asked";

/// What uv calls the folder of a Python for Windows x64 before and after its release.
const PYTHON_NAME: (&str, &str) = ("cpython-", "-windows-x86_64-none");

/// The most bytes of a program that starts a tool with the Python beside it.
const LAUNCHER_BYTES_MAX: u64 = 4 * 1024 * 1024;

/// The whole environment of a run of uv: [`home_env`], the app's own folders for the cache and the
/// Pythons, no configuration file, and nothing written outside them. The environment uv makes
/// can be moved, holds files of its own, and has a Python for x64 on every Windows computer, since
/// not every lock names wheels for arm64. Input: the setup folders. Output: the pairs.
fn uv_env(setup: &SetupFolders) -> Vec<(&'static str, OsString)> {
    let mut env = home_env(setup);
    env.extend([
        ("UV_CACHE_DIR", setup.home.join(CACHE).into_os_string()),
        (
            "UV_PYTHON_INSTALL_DIR",
            setup.setup.join(PYTHONS).into_os_string(),
        ),
    ]);
    env.extend(
        [
            ("UV_LINK_MODE", "copy"),
            ("UV_NO_CONFIG", "1"),
            ("UV_NO_PROGRESS", "1"),
            ("UV_PYTHON_ARCH", "x86_64"),
            ("UV_PYTHON_INSTALL_BIN", "0"),
            ("UV_PYTHON_INSTALL_REGISTRY", "0"),
            ("UV_VENV_RELOCATABLE", "1"),
        ]
        .map(|(name, value)| (name, value.into())),
    );
    env
}

/// The uv in the app's own folder for it. Input: the setup folder. Output: its path, or
/// `install_uv_missing` unless it is a plain file with no link on the way.
fn own_uv(setup: &Path) -> Result<PathBuf, &'static str> {
    let folder = standing(setup, UV_FOLDER);
    let leaf = folder.file_name().and_then(OsStr::to_str);
    let at = format!("{}/{UV}", leaf.ok_or(UV_MISSING)?);
    match Below::open(setup).and_then(|held| held.file(at.as_bytes())) {
        Ok(Some(_)) => Ok(folder.join(UV)),
        _ => Err(UV_MISSING),
    }
}

/// Installs or updates a pinned Python tool in a folder of its own, checked before it takes the
/// place of the one before. uv is first asked which release of the pin's Python it takes, and the
/// tool's environment is made with exactly that one, so it names that release's own folder and
/// not a link that later leads to another. A tool that stands whole from the same lock is kept.
/// After a new one took its place, the Pythons no tool names go. The caller holds the setup lock
/// and has checked that the recipe is the pin's. Inputs: the prepared setup folders, the pin, the
/// recipe and what runs a step with an environment. Output: what ran, a failed run of uv with what
/// it said included, which leaves the old tool.
///
/// # Errors
///
/// `install_uv_missing`, `install_tool_missing` when uv did well and left no whole tool, the
/// run's own code, or as [`filled`].
pub(in crate::sdk_install) fn install_tool(
    setup: &SetupFolders,
    pin: &ToolPin,
    recipe: &Recipe,
    run: impl Fn(&Step, &[(&str, OsString)]) -> Result<InstallResult, &'static str>,
) -> Result<Ran, &'static str> {
    let uv = own_uv(&setup.setup)?;
    let pythons = setup.setup.join(PYTHONS);
    if stands_from(&pythons, &setup.setup.join(pin.id), pin) {
        return Ok(Ran {
            code: 0,
            output: b"installed".to_vec(),
            env: Vec::new(),
        });
    }
    Below::open(&setup.setup)
        .and_then(|held| held.make(PYTHONS.as_bytes(), |_| Some(0o700)))
        .map_err(|_| STORE)?;
    let env = uv_env(setup);
    let hidden = [&setup.home, &pythons].map(|folder| folder.clone().into_os_string());
    let asked = setup.setup.join(STAGING).join(ASKED);
    let ran = filled(&setup.setup, pin.id, hidden.to_vec(), |out| {
        let steps = |recipe: &Recipe, venv: &Path| {
            let paths = InstallPaths {
                program: Some(uv.clone()),
                venv_python: Some(venv.join(SCRIPTS).join(PYTHON)),
                requirements: Some(out.join(LOCK_FILE)),
                venv: Some(venv.to_path_buf()),
                ..InstallPaths::default()
            };
            kernel_install::steps(recipe, &paths)
        };
        let first = steps(recipe, &asked)?;
        assert!(first[0].args[0] == "venv", "an environment is made first");
        if let Some(failed) = said(run(&first[0], &env)?) {
            return Ok(Some(failed));
        }
        let (_, taken) = python_of(&pythons, &asked).ok_or(TOOL_MISSING)?;
        let release = release_of(&taken, pin).ok_or(TOOL_MISSING)?;
        fs::write(out.join(LOCK_FILE), pin.lock).map_err(|_| STORE)?;
        for step in steps(&with_python(recipe, release), &out.join(VENV))? {
            if let Some(failed) = said(run(&step, &env)?) {
                return Ok(Some(failed));
            }
        }
        contained(out)?;
        if !whole(&pythons, out, pin) {
            return Err(TOOL_MISSING);
        }
        let beside = out.join(VENV).join(SCRIPTS).join(VERSION_FILE);
        fs::write(beside, pin.version).map_err(|_| STORE)?;
        Ok(Failed::None)
    })?;
    if ran.code == 0 {
        prune(&setup.setup);
    }
    Ok(ran)
}

/// Takes a Python tool away whole, and then the Pythons no tool names any more. The caller holds
/// the setup lock. Inputs: the private setup folder and the pin. Output: as [`remove`].
pub(in crate::sdk_install) fn remove_tool(setup: &Path, pin: &ToolPin) -> Result<(), &'static str> {
    remove(setup, pin.id)?;
    prune(setup);
    Ok(())
}

/// The folder a Python tool's own program is in. Inputs: the setup folder and the tool's id.
/// Output: it, or none when the tool is not installed or its Python is gone.
pub(in crate::sdk_install) fn tool_folder(setup: &Path, id: &str) -> Option<PathBuf> {
    let venv = standing(setup, id).join(VENV);
    python_of(&setup.join(PYTHONS), &venv)?;
    Some(venv.join(SCRIPTS))
}

/// The recipe with an exact release as its Python.
fn with_python(recipe: &Recipe, release: &str) -> Recipe {
    let mut exact = recipe.clone();
    if let Recipe::UvTool { python, .. } = &mut exact {
        release.clone_into(python);
    }
    exact
}

/// The leaf by which an environment names its Python and the leaf that leads to, which differ for
/// a link. Inputs: the folder of the Pythons and the environment. Output: both, or none unless a
/// Python is there and in that folder.
fn python_of(pythons: &Path, venv: &Path) -> Option<(OsString, OsString)> {
    let named = python_folder(&venv.join(SETTINGS))?;
    let real = canonical(&named).ok()?;
    let own = real.parent()? == canonical(pythons).ok()?;
    (own && real.join(PYTHON).is_file())
        .then(|| Some((named.file_name()?.into(), real.file_name()?.into())))?
}

/// The release in the name of a Python's folder. Inputs: the leaf and the pin. Output: it, or none
/// for anything but a CPython for Windows x64 of the version the pin asks for.
fn release_of<'a>(leaf: &'a OsStr, pin: &ToolPin) -> Option<&'a str> {
    let (before, after) = PYTHON_NAME;
    let release = leaf.to_str()?.strip_prefix(before)?.strip_suffix(after)?;
    let plain = release
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.');
    let rest = release.strip_prefix(pin.python)?;
    (plain && (rest.is_empty() || rest.starts_with('.'))).then_some(release)
}

/// Whether a tool's folder holds its program and an environment that runs wherever the folder is:
/// it names the folder of a Python of the pin itself, no link, and its program does not name the
/// folder it was made in. Inputs: the folder of the Pythons, the tool's folder and the pin.
fn whole(pythons: &Path, folder: &Path, pin: &ToolPin) -> bool {
    let venv = folder.join(VENV);
    let named = python_of(pythons, &venv)
        .is_some_and(|(named, real)| named == real && release_of(&real, pin).is_some());
    let Ok(held) = Below::open(&venv) else {
        return false;
    };
    let file = |name: &str| held.file(format!("{SCRIPTS}/{name}").as_bytes()).ok()?;
    named && file(PYTHON).is_some() && file(&format!("{}.exe", pin.id)).is_some_and(moves)
}

/// Whether a program that starts a tool can be moved: it is of a size one can have and holds no
/// path in the staging folder. Input: the opened program.
fn moves(program: fs::File) -> bool {
    let mut held = Vec::new();
    let read = program.take(LAUNCHER_BYTES_MAX + 1).read_to_end(&mut held);
    let staged = ["/", r"\"].map(|slash| [STAGING, OUT, VENV].join(slash).into_bytes());
    read.is_ok_and(|length| (1..=LAUNCHER_BYTES_MAX).contains(&(length as u64)))
        && !staged
            .iter()
            .any(|path| held.windows(path.len()).any(|part| part == path))
}

/// Whether a tool stands whole in its place from the pin's lock and with its version.
fn stands_from(pythons: &Path, folder: &Path, pin: &ToolPin) -> bool {
    let says = |file: PathBuf, text: &str| fs::read(file).is_ok_and(|held| held == text.as_bytes());
    let version = folder.join(VENV).join(SCRIPTS).join(VERSION_FILE);
    says(folder.join(LOCK_FILE), pin.lock)
        && says(version, pin.version)
        && whole(pythons, folder, pin)
}

/// Removes the Pythons that no tool names, with uv's links and what an ended download left. One
/// that runs stays whole, and so does every one while a tool does not tell which it needs; the
/// next install or removal of a tool tries again. Input: the private setup folder.
fn prune(setup: &Path) {
    let Some(needed) = needed(setup) else {
        return;
    };
    let _ = pruned(setup, &needed);
    let _ = cleared(setup);
}

/// The leaves of the Pythons that the tools in their places and the ones set aside name. Input:
/// the setup folder. Output: them, or none when one of the tools cannot be read.
fn needed(setup: &Path) -> Option<Vec<OsString>> {
    let mut needed = Vec::new();
    for pin in &TOOL_PINS {
        for place in [pin.id.to_owned(), format!("{}{ASIDE}", pin.id)] {
            let folder = setup.join(place);
            match fs::symlink_metadata(&folder) {
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => return None,
                Ok(_) => {}
            }
            let named = python_folder(&folder.join(VENV).join(SETTINGS))?;
            needed.extend(
                iter::once(named.clone())
                    .chain(canonical(&named))
                    .filter_map(|path| path.file_name().map(OsStr::to_owned)),
            );
        }
    }
    Some(needed)
}

/// Moves each folder of the Pythons that is not needed out of its place in one step, after the
/// links. Inputs: the setup folder and the needed leaves.
fn pruned(setup: &Path, needed: &[OsString]) -> io::Result<()> {
    cleared(setup)?;
    Below::open(setup)?.make(STAGING.as_bytes(), |_| Some(0o700))?;
    let mut folders = Vec::new();
    for entry in fs::read_dir(setup.join(PYTHONS))? {
        let entry = entry?;
        let leaf = entry.file_name();
        let kind = entry.file_type()?;
        if kind.is_file() || needed.iter().any(|one| one.eq_ignore_ascii_case(&leaf)) {
            continue;
        }
        if !kind.is_symlink() {
            folders.push(leaf);
        } else if cfg!(windows) {
            fs::remove_dir(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    for leaf in folders {
        let Some(leaf) = leaf.to_str() else { continue };
        let at = format!("{PYTHONS}/{leaf}");
        if !runs(&setup.join(&at)) {
            let _ = moved(setup, &at, &format!("{STAGING}/{leaf}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
