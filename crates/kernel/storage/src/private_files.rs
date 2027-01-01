//! Files and folders only their owner has rights to: how the host makes, replaces, opens and
//! checks each one that holds a record, a sign-in or what an agent did.
//!
//! On macOS and Linux that is a mode, `0600` for a file and `0700` for a folder. On Windows it is
//! an access list for the owner, Windows itself and the administrators, which a file or folder has
//! from its first moment and which takes nothing from the folder it is in. There a file is opened
//! as itself and never through a link or junction, one found with rights for anybody else is
//! refused, and so is every disk but a local NTFS one, since others keep no such list.
//!
//! An agent's home is the one place that is different on Windows. The home has such a list of its
//! own, and while the agent runs also the entry of its container. A file below the home has exactly
//! the list the home passes on, so the agent reads it while it runs, a new file in the middle of a
//! run too, and nobody but the owner does once the entry is taken off the home.

use std::io::{self, Read as _};
use std::path::{Component, Path};

#[cfg(test)]
mod tests;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(all(test, windows))]
mod windows_tests;

#[cfg(unix)]
pub use unix::{
    append, check, emptied, fresh, fresh_in_home, make_folder, make_folder_in_home, make_home,
    new_file, new_file_in_home, opened, remove_in_home, replace, sync_folder, unlinked,
};
#[cfg(windows)]
pub use windows::{
    append, check, emptied, fresh, fresh_in_home, make_folder, make_folder_in_home, make_home,
    new_file, new_file_in_home, opened, remove_in_home, replace, sync_folder, unlinked,
};

/// The way from an agent's home to a file below it. Inputs: the home and the file's path. Output:
/// the way, of at least one part, each a plain name.
///
/// # Panics
///
/// For any other path.
fn below_home<'path>(home: &Path, file: &'path Path) -> &'path Path {
    let below = file.strip_prefix(home).unwrap_or(Path::new(""));
    let mut parts = below.components().peekable();
    let named = parts.peek().is_some() && parts.all(|part| matches!(part, Component::Normal(_)));
    assert!(named, "the file is below the home");
    below
}

/// Writes a new private file below the home of a running agent as [`fresh_in_home`] does below one
/// that has not started. On Windows the one container that may be on the home is this agent's, and no
/// start or end of an agent changes the home's list until the file has it. Inputs: the home, the name
/// of the agent's container, which macOS and Linux have no use for, the file's path and the bytes.
///
/// # Errors
///
/// As [`fresh_in_home`]. On Windows also [`io::ErrorKind::TimedOut`] with nothing written when other
/// agents are starting or ending for ten seconds, and [`io::ErrorKind::InvalidInput`] for a name no
/// container has.
///
/// # Panics
///
/// For a path that is not below the home by plain names alone.
pub fn fresh_in_running_home(
    home: &Path,
    container: &str,
    file: &Path,
    bytes: &[u8],
) -> io::Result<()> {
    #[cfg(unix)]
    {
        let _ = container;
        fresh_in_home(home, file, bytes)
    }
    #[cfg(windows)]
    windows::fresh_while_it_runs(home, container, file, bytes)
}

/// Reads a private file whole. Input: its path. Output: its bytes.
///
/// # Errors
///
/// As [`opened`].
pub fn read(file: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    opened(file)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}
