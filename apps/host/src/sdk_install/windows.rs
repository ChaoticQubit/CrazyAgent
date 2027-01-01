use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::{fs, iter};

use kernel_processes::install::system_env;
use kernel_storage::folder::{Below, Stood, Stopped};

use super::archive::{OUT, PWSH, STORE, Source, UNPACK_FAILED, unpacked};
use super::{Ran, Recipe};
use crate::layout::{NODE_FOLDER, UV_FOLDER};

/// The target triple of this host.
#[cfg(windows)]
pub(super) const HOST_TARGET: &str = if cfg!(target_arch = "aarch64") {
    "aarch64-pc-windows-msvc"
} else {
    "x86_64-pc-windows-msvc"
};

/// The leaf of the app's own PowerShell 7 in the setup folder.
pub(super) const POWERSHELL_FOLDER: &str = "powershell";

/// The oldest PowerShell 7 of the computer's own that is used.
const POWERSHELL_MIN: [u16; 2] = [7, 4];

/// The leaf in the setup folder each install works in, under the setup lock.
const STAGING: &str = "download";

/// What the name of a tool's folder ends with while a new one takes its place.
const ASIDE: &str = ".old";

/// The leaf in a tool's folder of the file that holds its version.
const VERSION_FILE: &str = "crazyagent-version.txt";
const VERSION_BYTES_MAX: u64 = 64;

/// How often a folder is renamed again while another program has a file in it open.
const MOVES: usize = 5;

/// Downloads and checks one pinned archive, then puts it in the place of the one before as a
/// whole folder with its version written in it. The caller holds the setup lock. An install
/// that ends at any moment leaves the old tool or the new one, and the next one clears what it
/// left. Inputs: the private setup folder, a uv, Node or PowerShell recipe and its source.
/// Output: what ran, or the `install_*` code of the step that failed.
pub(super) fn install(setup: &Path, recipe: &Recipe, from: &Source) -> Result<Ran, &'static str> {
    let (name, version, new) = match recipe {
        Recipe::UvRelease { version, .. } => (UV_FOLDER, version, format!("{STAGING}/{OUT}")),
        Recipe::NodeArchive { version, .. } => {
            let top = format!("{STAGING}/{OUT}/{}", from.inside);
            (NODE_FOLDER, version, top)
        }
        Recipe::PowershellArchive { version, .. } => {
            (POWERSHELL_FOLDER, version, format!("{STAGING}/{OUT}"))
        }
        _ => return Err(UNPACK_FAILED),
    };
    settled(setup, name).map_err(|_| STORE)?;
    let env = system_env();
    let placed = unpacked(recipe, from, &setup.join(STAGING), &env).and_then(|_| {
        fs::write(setup.join(&new).join(VERSION_FILE), version)
            .and_then(|()| swapped(setup, &new, name))
            .map_err(|_| STORE)
    });
    let _ = cleared(setup);
    placed.map(|()| Ran {
        code: 0,
        output: b"installed".to_vec(),
        env: env.into_iter().map(|(_, value)| value).collect(),
    })
}

/// Takes a tool of the app's own away whole. The caller holds the setup lock. Inputs: the
/// private setup folder and the leaf of the tool's folder. Output: nothing, also when there is
/// none, or `install_store_unavailable` when it or a file of it stayed.
pub(super) fn remove(setup: &Path, name: &str) -> Result<(), &'static str> {
    settled(setup, name)
        .and_then(|()| match stands(setup, name)? {
            true => moved(setup, name, &format!("{STAGING}/gone")),
            false => Ok(()),
        })
        .and_then(|()| cleared(setup))
        .map_err(|_| STORE)
}

/// The folder a tool of the app's own is in: its place, or beside it where an install that
/// ended between its two renames left the old one. Inputs: the setup folder and the leaf.
/// Output: the folder, its place when there is none.
pub(super) fn standing(setup: &Path, name: &str) -> PathBuf {
    let place = setup.join(name);
    let aside = setup.join(format!("{name}{ASIDE}"));
    if fs::symlink_metadata(&place).is_err() && aside.is_dir() {
        aside
    } else {
        place
    }
}

/// The folders PowerShell 7 is taken from, in order: the app's own, then `PowerShell\7` of the
/// computer's folder for programs when the program there is at least 7.4. Inputs: the setup
/// folder, the folder for programs as the system names it, and how a program file's version is
/// read. Output: the folders.
pub(super) fn powershell_folders(
    setup: &Path,
    programs: Option<PathBuf>,
    version: impl Fn(&Path) -> Option<[u16; 4]>,
) -> Vec<PathBuf> {
    let of_computer = programs
        .map(|programs| programs.join("PowerShell").join("7"))
        .filter(|folder| {
            version(&folder.join(PWSH)).is_some_and(|found| found[..2] >= POWERSHELL_MIN[..])
        });
    iter::once(standing(setup, POWERSHELL_FOLDER))
        .chain(of_computer)
        .collect()
}

/// The version an install wrote beside a tool of the app's own. Input: the program file.
/// Output: it, or none for a program with no such file beside it.
pub(super) fn written_version(program: &Path) -> Option<String> {
    use std::io::Read;
    let file = fs::File::open(program.with_file_name(VERSION_FILE)).ok()?;
    let mut text = String::new();
    file.take(VERSION_BYTES_MAX)
        .read_to_string(&mut text)
        .ok()?;
    kernel_processes::run::Version::parse(&text)
        .ok()
        .map(String::from)
}

/// Makes the setup folder ready for an install or a removal: a fresh folder to work in, and the
/// tool in its own place, with what an ended install left there or beside it cleared. Inputs:
/// the setup folder and the leaf of the tool's folder.
fn settled(setup: &Path, name: &str) -> io::Result<()> {
    cleared(setup)?;
    Below::open(setup)?.make(STAGING.as_bytes(), |_| Some(0o700))?;
    let old = format!("{name}{ASIDE}");
    match (stands(setup, name)?, stands(setup, &old)?) {
        (_, false) => Ok(()),
        (true, true) => moved(setup, &old, &format!("{STAGING}/{old}")),
        (false, true) => moved(setup, &old, name),
    }
}

/// Puts a new folder in a tool's place with one rename, the old one set aside by another just
/// before, and put back when the new one cannot take its place. Inputs: the setup folder, the
/// new folder's path in it and the leaf of the tool's folder.
fn swapped(setup: &Path, new: &str, name: &str) -> io::Result<()> {
    let old = format!("{name}{ASIDE}");
    let had = stands(setup, name)?;
    if had {
        moved(setup, name, &old)?;
    }
    let placed = moved(setup, new, name);
    if had {
        let _ = match placed {
            Ok(()) => moved(setup, &old, &format!("{STAGING}/{old}")),
            Err(_) => moved(setup, &old, name),
        };
    }
    placed
}

/// Removes the folder an install worked in with everything in it. Input: the setup folder.
fn cleared(setup: &Path) -> io::Result<()> {
    Below::open(setup)?.remove_all_own(STAGING.as_bytes())
}

/// Whether a folder stands at a path. Inputs: the setup folder and the path in it. Output: the
/// answer, or an error for anything there that is no folder.
fn stands(setup: &Path, at: &str) -> io::Result<bool> {
    match Below::open(setup)?.stood(at.as_bytes())? {
        Stood::Folder(_) => Ok(true),
        Stood::Nothing => Ok(false),
        Stood::Thing(_) => Err(ErrorKind::NotADirectory.into()),
    }
}

/// Renames a folder in the setup folder to a path that is not taken, again for a while when
/// another program, such as one that looks for viruses, has a file in it open.
fn moved(setup: &Path, from: &str, to: &str) -> io::Result<()> {
    let once = || {
        let held = Below::open(setup)?;
        held.rename(from.as_bytes(), &held, to.as_bytes())
    };
    let stopped = |done: &io::Result<()>| {
        done.as_ref()
            .is_err_and(|error| Stopped::of(error).is_some())
    };
    let mut done = once();
    for _ in 1..MOVES {
        if !stopped(&done) {
            break;
        }
        done = once();
    }
    done
}

#[cfg(all(test, not(target_os = "linux")))]
mod tests;
