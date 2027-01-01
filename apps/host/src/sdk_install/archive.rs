use std::ffi::OsString;
use std::fs;
#[cfg(unix)]
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kernel_processes::install::{self as kernel_install, InstallPaths, Step};
use kernel_processes::run::file_sha256;

#[cfg(unix)]
use super::Ran;
use super::Recipe;
#[cfg(unix)]
use crate::layout::SetupFolders;

#[cfg(all(test, unix))]
mod tests;

const DOWNLOAD_FAILED: &str = "install_download_failed";
const CHECKSUM: &str = "install_checksum_mismatch";
pub(super) const UNPACK_FAILED: &str = "install_unpack_failed";
const VERSION_MISMATCH: &str = "install_version_mismatch";
pub(super) const STORE: &str = "install_store_unavailable";

/// The longest an unpack and a version check may take, and how much longer than curl's own
/// bound a download may.
const UNPACK_LIMIT: Duration = Duration::from_secs(5 * 60);
const VERSION_LIMIT: Duration = Duration::from_secs(30);
const DOWNLOAD_GRACE: u64 = 60;

/// The longest the programs of one archive's install may take together.
pub(super) const LONGEST: Duration = Duration::from_secs(
    kernel_install::LARGE_DOWNLOAD_SECS
        + DOWNLOAD_GRACE
        + 2 * UNPACK_LIMIT.as_secs()
        + VERSION_LIMIT.as_secs(),
);

/// The folder inside the staging folder an archive is unpacked in.
pub(super) const OUT: &str = "out";

/// The program file of PowerShell 7, and the variable that keeps it from sending usage data.
pub(super) const PWSH: &str = "pwsh.exe";
const TELEMETRY_OFF: &str = "POWERSHELL_TELEMETRY_OPTOUT";

/// How a Windows target triple ends.
const WINDOWS: &str = "-pc-windows-msvc";

/// Where a pinned archive is downloaded from and what it holds: for uv the program inside
/// it, for Node its one top folder, and nothing for PowerShell, whose archive has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) url: String,
    pub(super) inside: String,
}

/// The vendor's own download of a pinned uv, Node or PowerShell recipe. Input: the recipe. Output:
/// the source, or none for another recipe or a target with no release.
pub(super) fn source(recipe: &Recipe) -> Option<Source> {
    match recipe {
        Recipe::UvRelease {
            version, target, ..
        } => {
            let name = format!("uv-{target}");
            let (ending, inside) = if target.ends_with(WINDOWS) {
                ("zip", "uv.exe".to_owned())
            } else {
                ("tar.gz", format!("{name}/uv"))
            };
            Some(Source {
                url: format!(
                    "https://github.com/astral-sh/uv/releases/download/{version}/{name}.{ending}"
                ),
                inside,
            })
        }
        Recipe::NodeArchive {
            version, target, ..
        } => {
            let (platform, ending) = match target.as_str() {
                "aarch64-apple-darwin" => ("darwin-arm64", "tar.gz"),
                "x86_64-apple-darwin" => ("darwin-x64", "tar.gz"),
                "aarch64-unknown-linux-gnu" => ("linux-arm64", "tar.gz"),
                "x86_64-unknown-linux-gnu" => ("linux-x64", "tar.gz"),
                "aarch64-pc-windows-msvc" => ("win-arm64", "zip"),
                "x86_64-pc-windows-msvc" => ("win-x64", "zip"),
                _ => return None,
            };
            let top = format!("node-v{version}-{platform}");
            Some(Source {
                url: format!("https://nodejs.org/dist/v{version}/{top}.{ending}"),
                inside: top,
            })
        }
        Recipe::PowershellArchive {
            version, target, ..
        } => {
            let platform = match target.as_str() {
                "aarch64-pc-windows-msvc" => "win-arm64",
                "x86_64-pc-windows-msvc" => "win-x64",
                _ => return None,
            };
            Some(Source {
                url: format!(
                    "https://github.com/PowerShell/PowerShell/releases/download/v{version}/PowerShell-{version}-{platform}.zip"
                ),
                inside: String::new(),
            })
        }
        _ => None,
    }
}

/// Downloads one pinned archive, keeps it only when its SHA-256 is the recipe's, unpacks
/// it in a fresh private folder, runs the program's `--version` and moves it into place
/// with one rename. The caller holds the setup lock. Inputs: the setup folders, a uv or
/// Node recipe and its source. Output: what ran, or the `install_*` code of the step that
/// failed, which leaves an earlier install as it was.
#[cfg(unix)]
pub(super) fn install(
    setup: &SetupFolders,
    recipe: &Recipe,
    from: &Source,
) -> Result<Ran, &'static str> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let id = format!("{}-{nanos}", std::process::id());
    let staging =
        kernel_processes::run::staging_folder(&setup.setup, "download", &id).map_err(|_| STORE)?;
    let mut env = kernel_install::system_env();
    env.push(("HOME", setup.home.clone().into_os_string()));
    let placed = unpacked(recipe, from, &staging, &env).and_then(|kept| match recipe {
        Recipe::UvRelease { .. } => place_uv(&kept, &setup.uv),
        _ => swap(&kept, &setup.node, &staging.join("old")),
    });
    let _ = fs::remove_dir_all(&staging);
    placed.map(|()| Ran {
        code: 0,
        output: b"installed".to_vec(),
        env: env.into_iter().map(|(_, value)| value).collect(),
    })
}

/// Downloads one pinned archive into a staging folder, keeps it only when its SHA-256 is the
/// recipe's, unpacks it there and runs the program's `--version`. Nothing outside the staging
/// folder is touched. On Windows an archive that holds a link, or a name that leads out of its
/// folder or that Windows cannot hold, is refused. Inputs: a uv, Node or PowerShell recipe, its
/// source, the private staging folder and the whole environment of each program. Output: what
/// the source names inside the archive, or the `install_*` code of the step that failed.
pub(super) fn unpacked(
    recipe: &Recipe,
    from: &Source,
    staging: &Path,
    env: &[(&str, OsString)],
) -> Result<PathBuf, &'static str> {
    let (version, sha256, target, seconds) = match recipe {
        Recipe::UvRelease {
            version,
            sha256,
            target,
        }
        | Recipe::NodeArchive {
            version,
            sha256,
            target,
        } => (version, sha256, target, kernel_install::DOWNLOAD_SECS),
        Recipe::PowershellArchive {
            version,
            sha256,
            target,
        } => (version, sha256, target, kernel_install::LARGE_DOWNLOAD_SECS),
        _ => return Err(UNPACK_FAILED),
    };
    let archive = staging.join("archive");
    let out = staging.join(OUT);
    crate::layout::private_dirs()
        .create(&out)
        .map_err(|_| STORE)?;
    let uv = matches!(recipe, Recipe::UvRelease { .. });
    let paths = InstallPaths {
        archive: Some(archive.clone()),
        out: Some(out.clone()),
        source: Some(from.url.clone()),
        member: uv.then(|| from.inside.clone()),
        ..InstallPaths::default()
    };
    let steps = kernel_install::steps(recipe, &paths)?;
    let [fetch, listing @ .., unpack] = steps.as_slice() else {
        return Err(UNPACK_FAILED);
    };
    let limit = Duration::from_secs(seconds + DOWNLOAD_GRACE);
    let fetched = kernel_install::run(fetch, env, staging, limit)?;
    let size = fs::symlink_metadata(&archive)
        .ok()
        .filter(fs::Metadata::is_file)
        .map(|found| found.len());
    if fetched.code != 0 || size.is_none_or(|size| size > kernel_install::ARCHIVE_BYTES_MAX) {
        return Err(DOWNLOAD_FAILED);
    }
    if file_sha256(&archive).map_err(|_| CHECKSUM)? != *sha256 {
        return Err(CHECKSUM);
    }
    #[cfg(windows)]
    for list in listing {
        kernel_install::check_names(list, env, staging, UNPACK_LIMIT).map_err(|_| UNPACK_FAILED)?;
    }
    #[cfg(not(windows))]
    let _ = listing;
    if kernel_install::run(unpack, env, staging, UNPACK_LIMIT)?.code != 0 {
        return Err(UNPACK_FAILED);
    }
    if uv {
        let kept = out.join(&from.inside);
        check(&kept, version, env, staging)?;
        return Ok(kept);
    }
    let kept = if from.inside.is_empty() {
        out
    } else {
        out.join(&from.inside)
    };
    let found = fs::symlink_metadata(&kept).map_err(|_| UNPACK_FAILED)?;
    if !found.is_dir() {
        return Err(UNPACK_FAILED);
    }
    contained(&kept)?;
    let program = match recipe {
        Recipe::PowershellArchive { .. } => PWSH,
        _ if target.ends_with(WINDOWS) => "node.exe",
        _ => "bin/node",
    };
    check(&kept.join(program), version, env, staging)?;
    Ok(kept)
}

/// Refuses an unpacked tree that holds anything but folders, plain files and, but on Windows,
/// links that resolve inside it. Input: the tree's top folder. Output: nothing, or
/// `install_unpack_failed`.
pub(super) fn contained(top: &Path) -> Result<(), &'static str> {
    let real = fs::canonicalize(top).map_err(|_| UNPACK_FAILED)?;
    let mut pending = vec![real.clone()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder).map_err(|_| UNPACK_FAILED)? {
            let path = entry.map_err(|_| UNPACK_FAILED)?.path();
            let kind = fs::symlink_metadata(&path)
                .map_err(|_| UNPACK_FAILED)?
                .file_type();
            let inside = if kind.is_dir() {
                pending.push(path);
                true
            } else if kind.is_symlink() {
                !cfg!(windows) && fs::canonicalize(&path).is_ok_and(|to| to.starts_with(&real))
            } else {
                kind.is_file()
            };
            if !inside {
                return Err(UNPACK_FAILED);
            }
        }
    }
    Ok(())
}

/// Checks that a program is a plain file that runs and names the pinned version.
fn check(
    program: &Path,
    version: &str,
    env: &[(&str, OsString)],
    cwd: &Path,
) -> Result<(), &'static str> {
    let found = fs::symlink_metadata(program).map_err(|_| UNPACK_FAILED)?;
    if !found.is_file() {
        return Err(UNPACK_FAILED);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(program, fs::Permissions::from_mode(0o700)).map_err(|_| STORE)?;
    }
    let telemetry_off = program.ends_with(PWSH).then(|| (TELEMETRY_OFF, "1".into()));
    let asked = Step {
        program: program.to_owned(),
        args: vec!["--version".into()],
        env: telemetry_off.into_iter().collect(),
    };
    let ran = kernel_install::run(&asked, env, cwd, VERSION_LIMIT).map_err(|_| VERSION_MISMATCH)?;
    let named = String::from_utf8_lossy(&ran.output)
        .split_whitespace()
        .any(|word| word.strip_prefix('v').unwrap_or(word) == version);
    if ran.code == 0 && named {
        Ok(())
    } else {
        Err(VERSION_MISMATCH)
    }
}

#[cfg(unix)]
fn place_uv(program: &Path, folder: &Path) -> Result<(), &'static str> {
    crate::layout::private_dirs()
        .create(folder)
        .or_else(|refused| match refused.kind() {
            io::ErrorKind::AlreadyExists => Ok(()),
            _ => Err(refused),
        })
        .and_then(|()| fs::symlink_metadata(folder))
        .ok()
        .filter(fs::Metadata::is_dir)
        .and_then(|_| fs::rename(program, folder.join("uv")).ok())
        .ok_or(STORE)
}

/// Puts a new folder where an old one may be, keeping the old one when the move fails.
#[cfg(unix)]
fn swap(new: &Path, at: &Path, aside: &Path) -> Result<(), &'static str> {
    let had = fs::symlink_metadata(at).is_ok();
    if had {
        fs::rename(at, aside).map_err(|_| STORE)?;
    }
    if fs::rename(new, at).is_err() {
        if had {
            let _ = fs::rename(aside, at);
        }
        return Err(STORE);
    }
    Ok(())
}
