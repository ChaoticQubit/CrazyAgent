//! The install of one pinned Python tool with the app's own uv, under the setup folder.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use installers::ToolPin;
use kernel_processes::finding::permission_fix::tighten_setup;
use kernel_processes::install::{self as kernel_install, InstallPaths};
use kernel_processes::run::{private_folder, staging_folder};
use kernel_sandbox::python_tool::PythonTool;

use super::{Ran, Recipe};
use crate::layout::SetupFolders;

#[cfg(test)]
mod tests;

const UV_MISSING: &str = "install_uv_missing";
const TOOL_MISSING: &str = "install_tool_missing";
const STORE: &str = "install_store_unavailable";

/// The longest one uv step may take.
const UV_LIMIT: Duration = Duration::from_secs(15 * 60);

/// The longest the two uv steps of one install may take together.
pub(super) const LONGEST: Duration = UV_LIMIT.saturating_mul(2);

/// The requirements file uv reads, kept in the environment it made.
const LOCK_FILE: &str = "requirements.txt";

/// The leaf under the setup folder of the links to the installed tools' programs.
pub(super) const PROGRAMS_FOLDER: &str = "bin";

/// The app's own install of one Python tool. Inputs: the setup folders and the tool's id.
/// Output: it, or none when the app has not installed it or its environment is broken.
pub(crate) fn installed(setup: &SetupFolders, id: &str) -> Option<PythonTool> {
    PythonTool::of(&setup.setup.join(PROGRAMS_FOLDER).join(id))
}

/// Installs a tool's pin with the uv in the setup folder, never one found on a search path:
/// a fresh environment under `uv/tools/<package>` that holds only wheels the lock names by
/// hash, then a link to the program under `bin`, then the older environments go. A tool
/// already linked from the same lock is kept. The caller holds the setup lock and has
/// checked that `recipe` is the pin's.
///
/// # Errors
///
/// `install_uv_missing`, `install_setup_unsafe`, `install_store_unavailable`, the run's
/// own code, or `install_tool_missing` when uv exits zero and leaves no program. A failed
/// install, a nonzero uv exit included, removes its environment and leaves the link.
pub(super) fn install(
    setup: &SetupFolders,
    pin: &ToolPin,
    recipe: &Recipe,
) -> Result<Ran, &'static str> {
    let uv = setup.uv.join("uv");
    if !fs::symlink_metadata(&uv).is_ok_and(|found| found.is_file()) {
        return Err(UV_MISSING);
    }
    let bin = setup.setup.join(PROGRAMS_FOLDER);
    let home = setup.uv.join("tools").join(pin.package);
    let cache = setup.uv.join("cache");
    let pythons = setup.uv.join("python");
    let python_bin = setup.uv.join("python-bin");
    own_folders(setup)?;
    for folder in [&bin, &home, &cache, &pythons, &python_bin] {
        private_folder(folder).map_err(|_| "install_setup_unsafe")?;
    }
    let link = bin.join(pin.id);
    let done = |env| Ran {
        code: 0,
        output: b"installed".to_vec(),
        env,
    };
    if linked(&link, &home, pin) {
        return Ok(done(Vec::new()));
    }
    let paths = [
        ("PATH", OsString::from("/usr/bin:/bin")),
        ("HOME", setup.home.clone().into_os_string()),
        ("UV_CACHE_DIR", cache.into_os_string()),
        ("UV_PYTHON_INSTALL_DIR", pythons.clone().into_os_string()),
        ("UV_PYTHON_BIN_DIR", python_bin.into_os_string()),
    ];
    let hidden: Vec<OsString> = paths.iter().map(|(_, value)| value.clone()).collect();
    let env: Vec<(&str, OsString)> = paths
        .into_iter()
        .chain([
            ("UV_NO_CONFIG", OsString::from("1")),
            ("UV_NO_PROGRESS", OsString::from("1")),
        ])
        .collect();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let staged = staging_folder(&home, "env", &format!("{nanos:024}")).map_err(|_| STORE)?;
    let result =
        staged_install(setup, pin, recipe, &uv, &staged, &env).and_then(|failed| match failed {
            Some((code, output)) => Ok(Ran {
                code,
                output,
                env: hidden.clone(),
            }),
            None => {
                for tree in [&pythons, &staged] {
                    tighten_setup(&setup.setup, tree)?;
                }
                place(&staged.join("venv").join("bin").join(pin.id), &link)?;
                Ok(done(hidden.clone()))
            }
        });
    if result.as_ref().is_ok_and(|ran| ran.code == 0) {
        prune(&home, &staged);
    } else {
        let _ = fs::remove_dir_all(&staged);
    }
    result
}

/// Removes a tool: the link to its program first, so it is found no more, then every
/// environment of it. The caller holds the setup lock.
///
/// # Errors
///
/// `install_setup_unsafe`, or `install_store_unavailable` when something stayed.
pub(super) fn remove(setup: &SetupFolders, pin: &ToolPin) -> Result<(), &'static str> {
    let bin = setup.setup.join(PROGRAMS_FOLDER);
    let home = setup.uv.join("tools").join(pin.package);
    own_folders(setup)?;
    for folder in [&bin, &home] {
        private_folder(folder).map_err(|_| "install_setup_unsafe")?;
    }
    match fs::remove_file(bin.join(pin.id)) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(STORE),
        _ => {}
    }
    fs::remove_dir_all(home).map_err(|_| STORE)
}

/// Refuses when uv's folder or the one of its tools is a link, so nothing outside the setup
/// folder is written or removed. Input: the setup folders. Output: done, or
/// `install_setup_unsafe`.
fn own_folders(setup: &SetupFolders) -> Result<(), &'static str> {
    for folder in [&setup.uv, &setup.uv.join("tools")] {
        match fs::symlink_metadata(folder) {
            Ok(found) if found.is_dir() => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            _ => return Err("install_setup_unsafe"),
        }
    }
    Ok(())
}

/// Runs the recipe's uv steps into `staged`. Output: the exit code and output of the step
/// that failed, or none once the program is there.
fn staged_install(
    setup: &SetupFolders,
    pin: &ToolPin,
    recipe: &Recipe,
    uv: &Path,
    staged: &Path,
    env: &[(&str, OsString)],
) -> Result<Option<(u32, Vec<u8>)>, &'static str> {
    let requirements = staged.join(LOCK_FILE);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&requirements)
        .and_then(|mut file| file.write_all(pin.lock.as_bytes()))
        .map_err(|_| STORE)?;
    let venv = staged.join("venv");
    let paths = InstallPaths {
        program: Some(uv.to_path_buf()),
        venv_python: Some(venv.join("bin").join("python")),
        requirements: Some(requirements),
        venv: Some(venv),
        ..InstallPaths::default()
    };
    for step in kernel_install::steps(recipe, &paths)? {
        let ran = kernel_install::run(&step, env, &setup.home, UV_LIMIT)?;
        if ran.code != 0 {
            let output = if ran.stderr.is_empty() {
                ran.output
            } else {
                ran.stderr
            };
            return Ok(Some((ran.code, output)));
        }
    }
    let program = staged.join("venv").join("bin").join(pin.id);
    let runs = fs::symlink_metadata(program)
        .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0);
    if runs { Ok(None) } else { Err(TOOL_MISSING) }
}

/// Whether the program link already points into an environment of this tool made from this
/// lock, with its program and Python still there.
fn linked(link: &Path, home: &Path, pin: &ToolPin) -> bool {
    let Ok(target) = fs::read_link(link) else {
        return false;
    };
    let Some(environment) = target.ancestors().nth(3) else {
        return false;
    };
    environment.parent() == Some(home)
        && target.is_file()
        && environment.join("venv/bin/python").exists()
        && fs::read(environment.join(LOCK_FILE)).is_ok_and(|text| text == pin.lock.as_bytes())
}

/// Points `link` at `program` with one rename, so a reader never sees it missing.
fn place(program: &Path, link: &Path) -> Result<(), &'static str> {
    let staged: PathBuf = link.with_extension("new");
    let _ = fs::remove_file(&staged);
    symlink(program, &staged).map_err(|_| STORE)?;
    fs::rename(&staged, link).map_err(|_| STORE)
}

/// Removes every environment of a tool but the one in use; one that stays costs only disk.
fn prune(home: &Path, keep: &Path) {
    fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|listed| listed.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|listed| listed.path())
        .filter(|environment| environment != keep)
        .for_each(|stale| {
            let _ = fs::remove_dir_all(stale);
        });
}
