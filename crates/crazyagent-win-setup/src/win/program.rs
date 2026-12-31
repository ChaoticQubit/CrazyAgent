use super::sys::{Security, make_file, make_folder, program_files, remove_at_restart};
use crate::files::{BUSY, FRESH, OLD_MAX, PROGRAM, TASK, TOLD, leftover, old};
use crazyagent_win_sandbox::administrators_only;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

const FOLDER: &str = "CrazyAgent Agent Access";
const REPARSE_POINT: u32 = 0x400;
const TOLD_BYTES_MAX: usize = 16 * 1024;
/// SYSTEM and administrators own and change it; users may read and start it.
const SHARED_FOLDER: &str = "O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";
const SHARED_FILE: &str = "O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)";
/// SYSTEM and administrators only, so nobody else can hold it to keep a run waiting.
const OWN_FILE: &str = "O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)";

/// The folder of the lasting program, below the folder for programs, which only administrators
/// may change.
pub struct Home(PathBuf);

impl Home {
    /// Where the folder is, whether or not it is there. Output: the folder, or the error.
    pub fn new() -> io::Result<Self> {
        Ok(Self(program_files()?.join(FOLDER)))
    }

    /// The lasting program's path. Output: the path.
    pub fn program(&self) -> PathBuf {
        self.0.join(PROGRAM)
    }

    /// Whether the lasting program is there and only administrators can change it. Output:
    /// nothing, or why it must not be started.
    pub fn trusted(&self) -> Result<PathBuf, String> {
        let program = self.program();
        plain(&self.0)
            .and_then(|()| plain(&program))
            .map_err(|error| format!("{}: {error}", program.display()))?;
        administrators_only(&program).map_err(|error| error.to_string())?;
        Ok(program)
    }

    /// Makes the folder, or checks the one that is there. Output: nothing, or why it cannot be
    /// used.
    fn made(&self) -> Result<(), String> {
        let failed = |error: io::Error| format!("{}: {error}", self.0.display());
        make_folder(&self.0, &Security::new(SHARED_FOLDER).map_err(failed)?).map_err(failed)?;
        plain(&self.0).map_err(failed)?;
        administrators_only(&self.0).map_err(|error| error.to_string())
    }

    /// Puts the lasting program in its folder: written whole under another name, then renamed,
    /// so a run that stops half way leaves the old one or none. Input: the program's bytes.
    /// Output: its path, or why it is not there.
    pub fn place(&self, bytes: &[u8]) -> Result<PathBuf, String> {
        if bytes.is_empty() {
            return Err("this build carries no program to install".into());
        }
        self.made()?;
        let _busy = self.alone().map_err(|error| error.to_string())?;
        let program = self.program();
        let written = || -> io::Result<()> {
            if fs::read(&program).is_ok_and(|there| there == bytes) {
                return Ok(());
            }
            let fresh = self.0.join(FRESH);
            write_new(&fresh, SHARED_FILE, bytes)?;
            if program.exists() {
                self.retire()?;
            }
            fs::rename(&fresh, &program)
        };
        written().map_err(|error| format!("{}: {error}", program.display()))?;
        self.trusted()
    }

    /// Waits until no other run changes anything, and keeps others waiting while the answer
    /// lives. Output: the held file, or the error.
    pub fn alone(&self) -> io::Result<File> {
        let busy = self.0.join(BUSY);
        let held = match make_file(&busy, &Security::new(OWN_FILE)?) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                fs::OpenOptions::new().read(true).write(true).open(&busy)?
            }
            made => made?,
        };
        held.lock()?;
        Ok(held)
    }

    /// Moves the program that may still run out of the way and removes it, now or at the next
    /// restart. Its new name is never used again before then, so what is installed later stays.
    fn retire(&self) -> io::Result<()> {
        let old = (0..OLD_MAX)
            .map(|at| self.0.join(old(at)))
            .find(|old| !old.exists())
            .ok_or_else(|| io::Error::other("too many old programs wait for a restart"))?;
        fs::rename(self.program(), &old)?;
        fs::remove_file(&old).or_else(|_| remove_at_restart(&old))
    }

    /// Writes the start-up task's text where only administrators can change it. Input: the
    /// bytes. Output: the file's path, or the error.
    pub fn task_file(&self, bytes: &[u8]) -> io::Result<PathBuf> {
        let path = self.0.join(TASK);
        write_new(&path, OWN_FILE, bytes)?;
        Ok(path)
    }

    /// Leaves what the run did for the program that waits for it and for the owner. Input: the
    /// lines. Output: nothing, or the error.
    pub fn tell(&self, lines: &str) -> io::Result<()> {
        write_new(&self.0.join(TOLD), SHARED_FILE, lines.as_bytes())
    }

    /// What the last run left, at most 16 KiB of it. Output: the lines, empty when there are
    /// none.
    pub fn told(&self) -> String {
        let bytes = fs::read(self.0.join(TOLD)).unwrap_or_default();
        String::from_utf8_lossy(&bytes[..bytes.len().min(TOLD_BYTES_MAX)]).into_owned()
    }

    /// Removes the lasting program, every file a stopped run left beside it and the folder; what
    /// still runs goes at the next restart.
    /// Output: nothing, or the error.
    pub fn remove(&self) -> io::Result<()> {
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            if entry.file_name().to_str().is_some_and(leftover) {
                let path = entry.path();
                gone(fs::remove_file(&path)).or_else(|_| remove_at_restart(&path))?;
            }
        }
        if self.program().exists() {
            self.retire()?;
        }
        fs::remove_dir(&self.0).or_else(|_| remove_at_restart(&self.0))
    }
}

fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Refuses a link or junction. Input: the path. Output: nothing, or the error.
fn plain(path: &Path) -> io::Result<()> {
    if fs::symlink_metadata(path)?.file_attributes() & REPARSE_POINT != 0 {
        return Err(io::Error::other("it is a link"));
    }
    Ok(())
}

fn write_new(path: &Path, security: &'static str, bytes: &[u8]) -> io::Result<()> {
    gone(fs::remove_file(path))?;
    let mut file = make_file(path, &Security::new(security)?)?;
    file.write_all(bytes)?;
    file.sync_all()
}
