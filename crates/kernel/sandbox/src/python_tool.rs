use crate::paths::{canonical, clean_absolute};
use crate::profile::consts::SYSTEM_READ_ROOTS;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

#[cfg(all(test, unix))]
mod tests;

/// The file a Python environment names its Python in.
const SETTINGS: &str = "pyvenv.cfg";

/// The most bytes read of [`SETTINGS`].
const SETTINGS_BYTES_MAX: u64 = 4096;

/// A Python program in an environment of its own, as uv installs one: `bin/<name>` beside the
/// `pyvenv.cfg` that names the Python it runs on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PythonTool {
    program: PathBuf,
    bin: PathBuf,
    folders: Vec<PathBuf>,
    link: Option<PathBuf>,
}

impl PythonTool {
    /// Reads what a program needs to run. Input: the program or a link to it. Output: the
    /// tool, or none for a program that is no regular file in the `bin` of an environment, or
    /// whose Python is gone.
    pub fn of(program: &Path) -> Option<Self> {
        let program = canonical(program).ok().filter(|found| found.is_file())?;
        let bin = program.parent().filter(|bin| bin.ends_with("bin"))?;
        let environment = bin.parent()?;
        let named = python_folder(&environment.join(SETTINGS))?;
        let real = canonical(&named).ok().filter(|found| found.is_dir())?;
        let mut folders = vec![environment.to_path_buf()];
        let mut link = None;
        if !SYSTEM_READ_ROOTS.iter().any(|root| real.starts_with(root)) {
            let install = real.parent().filter(|_| real.ends_with("bin"))?;
            folders.push(install.to_path_buf());
            link = named
                .parent()
                .filter(|named| *named != install)
                .filter(|named| fs::symlink_metadata(named).is_ok_and(|found| found.is_symlink()))
                .filter(|named| {
                    named
                        .parent()
                        .is_some_and(|above| canonical(above).is_ok_and(|real| real == above))
                })
                .map(Path::to_path_buf);
        }
        assert!(folders.iter().all(|folder| folder.is_absolute()));
        Some(Self {
            bin: bin.to_path_buf(),
            program,
            folders,
            link,
        })
    }

    /// The program's real file.
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// The folder the program is in, for a search path.
    pub fn bin(&self) -> &Path {
        &self.bin
    }

    /// The folders the program reads: its environment, then its Python's install unless every
    /// sandbox reads that already.
    pub fn folders(&self) -> &[PathBuf] {
        &self.folders
    }

    /// The version link the environment reaches its Python's install by, when it uses one.
    pub fn link(&self) -> Option<&Path> {
        self.link.as_deref()
    }
}

/// The folder an environment's settings name its Python in. Input: the file. Output: the
/// folder as written, or none for a file that is a link, too long or names no clean path.
pub fn python_folder(settings: &Path) -> Option<PathBuf> {
    let about = fs::symlink_metadata(settings).ok()?;
    if !about.is_file() || about.len() > SETTINGS_BYTES_MAX {
        return None;
    }
    let mut held = Vec::new();
    let mut opened = fs::File::open(settings).ok()?.take(SETTINGS_BYTES_MAX);
    opened.read_to_end(&mut held).ok()?;
    for line in std::str::from_utf8(&held).ok()?.lines() {
        if let Some(("home", folder)) = line.split_once('=').map(|(key, at)| (key.trim(), at)) {
            let folder = PathBuf::from(folder.trim());
            return clean_absolute(&folder).then_some(folder);
        }
    }
    None
}
