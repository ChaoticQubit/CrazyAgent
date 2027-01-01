//! The install of one pinned npm package in a folder of its own under the setup folder, kept
//! only when the tarball npm fetched and the program inside it are the ones the pin names.

use std::ffi::OsString;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use installers::{IGNORE_SCRIPTS, NpmPin};
#[cfg(unix)]
use kernel_processes::finding::permission_fix::tighten_setup;
use kernel_processes::install::{self as kernel_install, Step};
#[cfg(unix)]
use kernel_processes::run::{private_folder, staging_folder};
use kernel_storage::folder::Below;
use serde_json::Value;
use sha2::{Digest as _, Sha512};

use super::Ran;
use super::pinned::{NPM_LIMIT, said, started};
use crate::layout::SetupFolders;

#[cfg(all(test, unix))]
mod tests;

#[cfg(unix)]
const STORE: &str = "install_store_unavailable";
const INCOMPLETE: &str = "install_tool_missing";
const TARBALL_MISMATCH: &str = "install_tarball_mismatch";
const PROGRAM_MISMATCH: &str = "install_program_mismatch";

/// The leaf under the setup folder that holds one folder for each installed version.
pub(super) const SHELF: &str = "npm";
const MODULES: &str = "node_modules";
/// Where npm records the hash of every tarball it unpacked.
const RECORD: &str = ".package-lock.json";
const RECORD_BYTES_MAX: u64 = 8 * 1024 * 1024;
const PROGRAM_BYTES_MAX: u64 = 16 * 1024 * 1024;

fn shelf(setup: &SetupFolders) -> PathBuf {
    #[cfg(unix)]
    {
        setup.setup.join(SHELF)
    }
    #[cfg(windows)]
    {
        super::windows::standing(&setup.setup, SHELF)
    }
}

fn folder_name(pin: &NpmPin) -> String {
    format!("{}@{}", pin.package, pin.version)
}

/// Installs a pin with the npm given, with every package script off, into a staging folder
/// that takes the version's name only after [`judged`] passed it; then every other version
/// goes. A version that is there and passes is kept and nothing runs. The caller holds the
/// setup lock. Inputs: the setup folders, the pinned Node's npm, the pin and the whole
/// environment npm gets. Output: what ran.
///
/// # Errors
///
/// `install_store_unavailable`, `install_setup_unsafe`, the run's own code,
/// `install_tool_missing` when npm ends well and leaves no such package,
/// `install_tarball_mismatch` or `install_program_mismatch`. A failed install, a nonzero npm
/// exit included, leaves what was installed before.
#[cfg(unix)]
pub(super) fn install(
    setup: &SetupFolders,
    npm: &Step,
    pin: &NpmPin,
    env: &[(&'static str, OsString)],
) -> Result<Ran, &'static str> {
    let shelf = shelf(setup);
    private_folder(&shelf).map_err(|_| "install_setup_unsafe")?;
    let home = shelf.join(folder_name(pin));
    let done = |env| Ran {
        code: 0,
        output: b"installed".to_vec(),
        env,
    };
    if judged(&home, pin).is_ok() {
        return Ok(done(Vec::new()));
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let staged = staging_folder(&shelf, pin.id, &format!("{nanos:024}")).map_err(|_| STORE)?;
    let hidden = || env.iter().map(|(_, value)| value.clone()).collect();
    let result = fetch(setup, npm, pin, env, &staged).and_then(|failed| {
        if let Some((code, output)) = failed {
            return Ok(Ran {
                code,
                output,
                env: hidden(),
            });
        }
        tighten_setup(&setup.setup, &staged)?;
        judged(&staged, pin)?;
        if fs::symlink_metadata(&home).is_ok() {
            fs::remove_dir_all(&home).map_err(|_| STORE)?;
        }
        fs::rename(&staged, &home).map_err(|_| STORE)?;
        Ok(done(hidden()))
    });
    if result.as_ref().is_ok_and(|ran| ran.code == 0) {
        keep_only(&shelf, &home);
    } else {
        let _ = fs::remove_dir_all(&staged);
    }
    result
}

/// Installs a pin as [`install`] does on macOS and Linux, into a new folder that takes the place
/// of the whole shelf with one rename once [`judged`] passed it. Inputs and output: as there.
///
/// # Errors
///
/// As [`super::windows::filled`], the run's own code, or the code of a check that failed.
#[cfg(any(windows, all(test, not(target_os = "linux"))))]
pub(super) fn install_whole(
    setup: &SetupFolders,
    npm: &Step,
    pin: &NpmPin,
    env: &[(&'static str, OsString)],
) -> Result<Ran, &'static str> {
    use super::windows::{filled, standing};
    if judged(&standing(&setup.setup, SHELF).join(folder_name(pin)), pin).is_ok() {
        return Ok(Ran {
            code: 0,
            output: b"installed".to_vec(),
            env: Vec::new(),
        });
    }
    let hidden = env.iter().map(|(_, value)| value.clone()).collect();
    filled(&setup.setup, SHELF, hidden, |out| {
        let home = out.join(folder_name(pin));
        fs::create_dir(&home).map_err(|_| super::archive::STORE)?;
        let failed = fetch(setup, npm, pin, env, &home)?;
        if failed.is_none() {
            super::archive::contained(out)?;
            judged(&home, pin)?;
        }
        Ok(failed)
    })
}

/// Removes every installed version. The caller holds the setup lock. Input: the setup
/// folders. Output: nothing, or `install_setup_unsafe`, or `install_store_unavailable` when
/// something stayed.
#[cfg(unix)]
pub(super) fn remove(setup: &SetupFolders) -> Result<(), &'static str> {
    let shelf = shelf(setup);
    private_folder(&shelf).map_err(|_| "install_setup_unsafe")?;
    fs::remove_dir_all(shelf).map_err(|_| STORE)
}

/// Runs npm into `staged`. Output: the exit code and what npm said when it failed, or none.
fn fetch(
    setup: &SetupFolders,
    npm: &Step,
    pin: &NpmPin,
    env: &[(&'static str, OsString)],
    staged: &Path,
) -> Result<Option<(u32, Vec<u8>)>, &'static str> {
    let mut args: Vec<OsString> = vec!["install".into(), "--prefix".into(), staged.into()];
    args.extend(
        [
            IGNORE_SCRIPTS,
            "--no-save",
            "--no-audit",
            "--no-fund",
            "--no-update-notifier",
            "--loglevel=error",
        ]
        .map(OsString::from),
    );
    args.push(folder_name(pin).into());
    let step = started(npm, args, Vec::new());
    kernel_install::run(&step, env, &setup.home, NPM_LIMIT).map(said)
}

/// The installed program of a pin, checked again now, so a file changed since the install is
/// not answered. Inputs: the setup folders and the pin. Output: the program, or none.
pub(super) fn installed(setup: &SetupFolders, pin: &NpmPin) -> Option<PathBuf> {
    judged(&shelf(setup).join(folder_name(pin)), pin).ok()
}

/// Checks that a folder holds the pin's package: its version, the hash npm recorded for the
/// tarball, and the hash of the program file itself, with no link on the way. Inputs: the
/// folder and the pin. Output: the program, or the reason it is refused.
fn judged(folder: &Path, pin: &NpmPin) -> Result<PathBuf, &'static str> {
    let modules = folder.join(MODULES);
    let package = modules.join(pin.package);
    let real = |path: &PathBuf| fs::symlink_metadata(path).is_ok_and(|found| found.is_dir());
    if ![folder.to_path_buf(), modules.clone(), package.clone()]
        .iter()
        .all(real)
    {
        return Err(INCOMPLETE);
    }
    let said = |path: &Path| -> Option<Value> {
        serde_json::from_slice(&whole(path, RECORD_BYTES_MAX)?).ok()
    };
    let manifest = said(&package.join("package.json")).ok_or(INCOMPLETE)?;
    if manifest["name"] != pin.package || manifest["version"] != pin.version {
        return Err(INCOMPLETE);
    }
    let record = said(&modules.join(RECORD)).ok_or(INCOMPLETE)?;
    let fetched = &record["packages"][format!("{MODULES}/{}", pin.package)];
    if fetched["version"] != pin.version || fetched["integrity"] != pin.integrity {
        return Err(TARBALL_MISMATCH);
    }
    let program = package.join(pin.program);
    let bytes = whole(&program, PROGRAM_BYTES_MAX).ok_or(PROGRAM_MISMATCH)?;
    let hash = format!("sha512-{}", STANDARD.encode(Sha512::digest(&bytes)));
    if hash != pin.program_integrity {
        return Err(PROGRAM_MISMATCH);
    }
    Ok(program)
}

/// The bytes of a regular file that is no link and holds at most `most`. Output: them, or none.
fn whole(path: &Path, most: u64) -> Option<Vec<u8>> {
    let folder = Below::open(path.parent()?).ok()?;
    let mut file = folder.file(path.file_name()?.as_encoded_bytes()).ok()??;
    let length = file.metadata().ok()?.len();
    if length > most {
        return None;
    }
    let mut bytes = vec![0; usize::try_from(length).ok()?];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// Removes every folder on the shelf but the one in use; one that stays costs only disk.
#[cfg(unix)]
fn keep_only(shelf: &Path, home: &Path) {
    let Ok(versions) = fs::read_dir(shelf) else {
        return;
    };
    for version in versions.filter_map(Result::ok) {
        let real = version.file_type().is_ok_and(|kind| kind.is_dir());
        if real && version.path() != home {
            let _ = fs::remove_dir_all(version.path());
        }
    }
}
