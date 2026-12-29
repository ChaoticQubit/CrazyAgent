use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kernel_processes::install::{self as kernel_install, InstallPaths};
use kernel_processes::run::{file_sha256, staging_folder};

use super::{Ran, Recipe};
use crate::layout::SetupFolders;

#[cfg(test)]
mod tests;

const DOWNLOAD_FAILED: &str = "install_download_failed";
const CHECKSUM: &str = "install_checksum_mismatch";
const UNPACK_FAILED: &str = "install_unpack_failed";
const VERSION_MISMATCH: &str = "install_version_mismatch";
const STORE: &str = "install_store_unavailable";

/// The longest one download, unpack and version check may take.
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(6 * 60);
const UNPACK_LIMIT: Duration = Duration::from_secs(5 * 60);
const VERSION_LIMIT: Duration = Duration::from_secs(30);

/// The only search path an install child is given: `tar` starts `gzip` from it.
const SYSTEM_PATH: &str = "/usr/bin:/bin";

/// Where a pinned archive is downloaded from and what it holds: for uv the program inside
/// it, for Node its one top folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) url: String,
    pub(super) inside: String,
}

/// The vendor's own download of a pinned uv or Node recipe. Input: the recipe. Output:
/// the source, or none for another recipe or a target with no release.
pub(super) fn source(recipe: &Recipe) -> Option<Source> {
    match recipe {
        Recipe::UvRelease {
            version, target, ..
        } => {
            let name = format!("uv-{target}");
            Some(Source {
                url: format!(
                    "https://github.com/astral-sh/uv/releases/download/{version}/{name}.tar.gz"
                ),
                inside: format!("{name}/uv"),
            })
        }
        Recipe::NodeArchive {
            version, target, ..
        } => {
            let platform = match target.as_str() {
                "aarch64-apple-darwin" => "darwin-arm64",
                "x86_64-apple-darwin" => "darwin-x64",
                "aarch64-unknown-linux-gnu" => "linux-arm64",
                "x86_64-unknown-linux-gnu" => "linux-x64",
                _ => return None,
            };
            let top = format!("node-v{version}-{platform}");
            Some(Source {
                url: format!("https://nodejs.org/dist/v{version}/{top}.tar.gz"),
                inside: top,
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
pub(super) fn install(
    setup: &SetupFolders,
    recipe: &Recipe,
    from: &Source,
) -> Result<Ran, &'static str> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let id = format!("{}-{nanos}", std::process::id());
    let staging = staging_folder(&setup.setup, "download", &id).map_err(|_| STORE)?;
    let env = [
        ("PATH", OsString::from(SYSTEM_PATH)),
        ("HOME", setup.home.clone().into_os_string()),
    ];
    let result = staged(setup, recipe, from, &staging, &env);
    let _ = fs::remove_dir_all(&staging);
    result.map(|()| Ran {
        code: 0,
        output: b"installed".to_vec(),
        env: env.into_iter().map(|(_, value)| value).collect(),
    })
}

fn staged(
    setup: &SetupFolders,
    recipe: &Recipe,
    from: &Source,
    staging: &Path,
    env: &[(&str, OsString)],
) -> Result<(), &'static str> {
    let (version, sha256, member) = match recipe {
        Recipe::UvRelease {
            version, sha256, ..
        } => (version, sha256, Some(from.inside.clone())),
        Recipe::NodeArchive {
            version, sha256, ..
        } => (version, sha256, None),
        _ => return Err(UNPACK_FAILED),
    };
    let archive = staging.join("archive.tar.gz");
    let out = staging.join("out");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&out)
        .map_err(|_| STORE)?;
    let uv = member.is_some();
    let paths = InstallPaths {
        archive: Some(archive.clone()),
        out: Some(out.clone()),
        source: Some(from.url.clone()),
        member,
        ..InstallPaths::default()
    };
    let steps = kernel_install::steps(recipe, &paths)?;
    let [fetch, unpack] = steps.as_slice() else {
        return Err(UNPACK_FAILED);
    };
    let fetched = kernel_install::run(fetch, env, staging, DOWNLOAD_LIMIT)?;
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
    if kernel_install::run(unpack, env, staging, UNPACK_LIMIT)?.code != 0 {
        return Err(UNPACK_FAILED);
    }
    let kept = out.join(&from.inside);
    if uv {
        check(&kept, version, env, staging)?;
        place_uv(&kept, &setup.uv)
    } else {
        let found = fs::symlink_metadata(&kept).map_err(|_| UNPACK_FAILED)?;
        if !found.is_dir() {
            return Err(UNPACK_FAILED);
        }
        contained(&kept)?;
        check(&kept.join("bin").join("node"), version, env, staging)?;
        swap(&kept, &setup.node, &staging.join("old"))
    }
}

/// Refuses an unpacked tree that holds anything but folders, plain files and links that
/// resolve inside it. Input: the tree's top folder. Output: nothing, or
/// `install_unpack_failed`.
fn contained(top: &Path) -> Result<(), &'static str> {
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
                fs::canonicalize(&path).is_ok_and(|to| to.starts_with(&real))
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
    fs::set_permissions(program, fs::Permissions::from_mode(0o700)).map_err(|_| STORE)?;
    let args = [OsString::from("--version")];
    let (ok, output) = kernel_processes::run::run(program, &args, env, cwd, VERSION_LIMIT)
        .map_err(|_| VERSION_MISMATCH)?;
    let named = String::from_utf8_lossy(&output)
        .split_whitespace()
        .any(|word| word.strip_prefix('v').unwrap_or(word) == version);
    if ok && named {
        Ok(())
    } else {
        Err(VERSION_MISMATCH)
    }
}

fn place_uv(program: &Path, folder: &Path) -> Result<(), &'static str> {
    fs::DirBuilder::new()
        .mode(0o700)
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
