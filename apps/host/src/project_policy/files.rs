use std::fs;
use std::io::{self, Read};
use std::path::Path;

use sdk::Refusal;
use sdk::generated::project_policy::InstructionFile;

/// The instruction files of a project an import reads, by their path inside its folder, as
/// 2.4.4 names them.
pub const PROJECT_FILES: [&str; 4] = [
    "CLAUDE.md",
    ".claude/CLAUDE.md",
    "AGENTS.md",
    "CLAUDE.local.md",
];

/// The refusal for a name that is none of [`PROJECT_FILES`].
pub const NAME_REFUSED: &str = "process_import_name";

/// The folder of the host's own records inside a project, which no import reads.
const HOST_FOLDER: &str = kernel_common::names::CRAZYAGENT_DIRECTORY;

/// Reads one instruction file of a project. A link is followed only to a file inside the
/// project and outside its state folder, the file is opened without following a further
/// link or waiting on a pipe, and it must be a regular file the host's user owns, at most
/// `TEXT_BYTES_MAX` bytes of UTF-8 with no NUL. Inputs: the canonical project folder and
/// one of [`PROJECT_FILES`]. Output: not found, the text in chunks, or why the file is left
/// alone; `NAME_REFUSED` for another name.
pub(super) fn read(project: &Path, name: &str) -> Result<InstructionFile, Refusal> {
    if !PROJECT_FILES.contains(&name) {
        return Err(super::rejected(NAME_REFUSED));
    }
    let named = project.join(name);
    let answer = |found, chunks, refused: Option<&str>| InstructionFile {
        found,
        chunks,
        refused: refused.map(str::to_owned),
    };
    match fs::symlink_metadata(&named) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(answer(false, Vec::new(), None));
        }
        _ => {}
    }
    Ok(match text(project, &named) {
        Ok(text) => answer(true, crazyagent_plugin_context::chunks(&text), None),
        Err(code) => answer(true, Vec::new(), Some(code)),
    })
}

/// The checked text of one instruction file. Inputs: the canonical project folder and the
/// file as named. Output: the text, or a plain code.
fn text(project: &Path, named: &Path) -> Result<String, &'static str> {
    let target =
        kernel_sandbox::paths::canonical(named).map_err(|_| "process_import_unreadable")?;
    if !target.starts_with(project) || target.starts_with(project.join(HOST_FOLDER)) {
        return Err("process_import_outside");
    }
    let file = open_owned(&target)?;
    let most = crazyagent_plugin_context::TEXT_BYTES_MAX;
    let mut bytes = Vec::new();
    file.take(u64::try_from(most).expect("the bound fits u64") + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "process_import_unreadable")?;
    if bytes.len() > most {
        return Err("process_text_too_large");
    }
    let text = String::from_utf8(bytes).map_err(|_| "process_text_invalid")?;
    match text.contains('\0') {
        true => Err("process_text_invalid"),
        false => Ok(text),
    }
}

/// Opens a regular file the host's user owns, never through a link at its last part and
/// never waiting on a pipe. Input: the canonical path. Output: the file, or a plain code.
#[cfg(unix)]
fn open_owned(target: &Path) -> Result<fs::File, &'static str> {
    use rustix::fs::{Mode, OFlags};
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::RDONLY;
    let unreadable = "process_import_unreadable";
    let opened = rustix::fs::open(target, flags, Mode::empty()).map_err(|_| unreadable)?;
    let file = fs::File::from(opened);
    match is_own_file(&file) {
        Ok(true) => Ok(file),
        Ok(false) => Err("process_import_unsafe"),
        Err(_) => Err(unreadable),
    }
}

/// Whether an open file is a regular file of the user the host runs as.
#[cfg(unix)]
pub(super) fn is_own_file(file: &fs::File) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let held = file.metadata()?;
    Ok(held.is_file() && held.uid() == rustix::process::geteuid().as_raw())
}

/// The host has no judge of a file's owner on this system, so no file is read.
#[cfg(not(unix))]
fn open_owned(_: &Path) -> Result<fs::File, &'static str> {
    Err("process_import_unsafe")
}

#[cfg(all(test, unix))]
mod tests;
