use std::io;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

/// The file in a project's editor folder that holds its running server's token.
pub const FILE: &str = "token";

/// The characters of one token, each a hex digit from half a random byte.
pub const TOKEN_CHARS: usize = 64;

/// Writes the token of one server launch over the last one's, in a file of this user only.
/// Input: the project's private editor folder. Output: the file and the token.
///
/// # Errors
///
/// When the file cannot be written or no randomness comes.
pub fn issue(folder: &Path) -> io::Result<(PathBuf, String)> {
    let mut random = [0_u8; TOKEN_CHARS / 2];
    getrandom::fill(&mut random).map_err(io::Error::other)?;
    let halves = random.into_iter().flat_map(|byte| [byte >> 4, byte & 15]);
    let token: String = halves
        .filter_map(|half| char::from_digit(half.into(), 16))
        .collect();
    assert_eq!(token.len(), TOKEN_CHARS);
    let file = folder.join(FILE);
    super::replace(folder, &file, token.as_bytes()).map(|()| (file, token))
}

/// Removes a project's token, if one is there. Input: the editor folder.
///
/// # Errors
///
/// When a file is there and cannot be removed.
pub fn remove(folder: &Path) -> io::Result<()> {
    std::fs::remove_file(folder.join(FILE)).or_else(super::absent)
}
