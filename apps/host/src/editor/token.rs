use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

/// The file in a project's editor folder that holds its running server's token.
pub const FILE: &str = "token";

const TOKEN_BYTES: usize = 32;

/// The characters of one token.
pub const TOKEN_CHARS: usize = 2 * TOKEN_BYTES;

/// Writes the token of one server launch: fresh random hex digits in a new file of this user
/// only, after the last launch's is removed. Input: the project's private editor folder.
/// Output: the file and the token.
///
/// # Errors
///
/// When the old file stays, the new one cannot be written or no randomness comes.
pub fn issue(folder: &Path) -> io::Result<(PathBuf, String)> {
    remove(folder)?;
    let mut bytes = [0_u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| io::Error::other("editor_token_entropy"))?;
    let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(token.len(), TOKEN_CHARS);
    let path = folder.join(FILE);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(token.as_bytes())?;
    Ok((path, token))
}

/// Removes a project's token. Input: the editor folder.
///
/// # Errors
///
/// When a file is there and cannot be removed.
pub fn remove(folder: &Path) -> io::Result<()> {
    match fs::remove_file(folder.join(FILE)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
