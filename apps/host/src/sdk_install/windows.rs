use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{fs, iter};

use kernel_processes::install::system_env;
use kernel_storage::folder::{Below, Stood, Stopped};

use super::archive::{OUT, PWSH, STORE, Source, UNPACK_FAILED, unpacked};
use super::{Ran, Recipe};
use crate::layout::{NODE_FOLDER, SetupFolders, UV_FOLDER};

mod npm_tools;
mod uv_tools;
#[cfg(windows)]
pub(super) use npm_tools::{cli_folders, install_cli, npm, npm_env};
#[cfg(windows)]
pub(super) use uv_tools::{TOOL_LONGEST, UV_LIMIT, install_tool, remove_tool, tool_folder};

/// The code of a change that was not made because a program of the tool runs.
pub(super) const IN_USE: &str = "install_in_use";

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

/// What Windows answers for a file another program has open in a way that shuts others out.
const SHARING_VIOLATION: i32 = if cfg!(windows) { 32 } else { i32::MAX };

/// How often a folder is renamed again while another program has a file in it open.
const MOVES: usize = 5;

/// How long a program of a tool may still run before a change of the tool is refused, which is
/// more than asking one for its version takes, and how often that is looked at.
const USE_WAIT: Duration = Duration::from_secs(5);
const USE_STEP: Duration = Duration::from_millis(100);

/// What a run that failed ended with and said, none for one that did well.
type Failed = Option<(u32, Vec<u8>)>;

/// The environment of every run that installs a tool: the system's folders, and the install home in
/// the place of every folder of the owner. Input: the setup folders. Output: the pairs.
fn home_env(setup: &SetupFolders) -> Vec<(&'static str, OsString)> {
    let home = setup.home.as_os_str();
    let mut env = system_env();
    env.extend(
        ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"].map(|name| (name, home.into())),
    );
    env
}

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

/// Fills a new folder and puts it in the place of a tool's folder whole. The caller holds the
/// setup lock. An install that ends at any moment leaves the old tool or the new one, and the
/// next one clears what it left. Inputs: the private setup folder, the leaf of the tool's folder,
/// the values to keep out of what is told beside the new folder's path, and what fills and checks the folder it is given.
/// Output: what ran; a failed run keeps the old tool.
///
/// # Errors
///
/// The code of the filling, `install_in_use` while a program of the old tool runs, or
/// `install_store_unavailable`, each with the old tool kept.
pub(super) fn filled(
    setup: &Path,
    name: &str,
    mut hidden: Vec<OsString>,
    fill: impl FnOnce(&Path) -> Result<Failed, &'static str>,
) -> Result<Ran, &'static str> {
    settled(setup, name).map_err(|error| stayed(&error))?;
    let new = format!("{STAGING}/{OUT}");
    let out = setup.join(STAGING).join(OUT);
    hidden.push(out.clone().into_os_string());
    let placed = unused(setup, name)
        .and_then(|()| fs::create_dir(&out).map_err(|_| STORE))
        .and_then(|()| fill(&out))
        .and_then(|failed| {
            if failed.is_none() {
                unused(setup, name)?;
                swapped(setup, &new, name).map_err(|error| stayed(&error))?;
            }
            Ok(failed)
        });
    let _ = cleared(setup);
    let (code, output) = placed?.unwrap_or_else(|| (0, b"installed".to_vec()));
    Ok(Ran {
        code,
        output,
        env: hidden,
    })
}

/// Waits a while for the programs in a tool's folder to end. Inputs: the setup folder and the
/// leaf of the tool's folder. Output: nothing when none runs, or `install_in_use`. A script that
/// another program runs is not seen.
fn unused(setup: &Path, name: &str) -> Result<(), &'static str> {
    let until = Instant::now() + USE_WAIT;
    while runs(&setup.join(name)) {
        if Instant::now() >= until {
            return Err(IN_USE);
        }
        std::thread::sleep(USE_STEP);
    }
    Ok(())
}

/// Whether Windows refuses to open a program below a folder to write, as it does while the
/// program runs. Nothing is written. Input: the folder.
fn runs(folder: &Path) -> bool {
    let Ok(entries) = fs::read_dir(folder) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => runs(&path),
            Ok(kind) if kind.is_file() && is_program(&path) => fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .is_err_and(|error| error.raw_os_error() == Some(SHARING_VIOLATION)),
            _ => false,
        }
    })
}

fn is_program(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|end| {
        ["exe", "dll", "node", "pyd"]
            .iter()
            .any(|one| end.eq_ignore_ascii_case(one))
    })
}

/// The code of a folder that could not be put away or in its place.
fn stayed(error: &io::Error) -> &'static str {
    if Stopped::of(error).is_some() {
        IN_USE
    } else {
        STORE
    }
}

/// Takes a tool of the app's own away whole. The caller holds the setup lock. Inputs: the
/// private setup folder and the leaf of the tool's folder. Output: nothing once the tool is out of
/// its place, also when there was none and when a file of it cannot be deleted yet, which the next
/// install or removal clears; `install_in_use` while a program of it runs or
/// `install_store_unavailable`, each with the tool kept.
pub(super) fn remove(setup: &Path, name: &str) -> Result<(), &'static str> {
    unused(setup, name)?;
    settled(setup, name)
        .and_then(|()| match stands(setup, name)? {
            true => moved(setup, name, &format!("{STAGING}/gone")),
            false => Ok(()),
        })
        .map_err(|error| stayed(&error))?;
    let _ = cleared(setup);
    Ok(())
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
    Below::open(setup)?.remove_whole_own(STAGING.as_bytes())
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

#[cfg(test)]
mod tests;
