use crate::diff::{FILES_MAX, Status, TOO_LARGE as RAW_TOO_LARGE, raw};
use crate::{LISTING_BYTES_MAX, PATH_BYTES_MAX, object};

/// The most paths one `ls-files -s` check asks for.
pub const STAGED_PATHS_MAX: usize = 64;

/// A check listing that is not well formed.
pub const LISTING_INVALID: &str = "check_listing_invalid";
/// A check listing over its byte, record or path bound.
pub const TOO_LARGE: &str = "check_too_large";
/// An asked path with an unmerged entry, or listed twice.
pub const STAGED_UNSUPPORTED: &str = "check_staged_unsupported";
/// A check git ended with an exit code its reader does not answer for.
pub const GIT_FAILED: &str = "check_git_failed";
/// A change that adds or changes a gitlink, which no change set may land.
pub const EMBEDDED_REPOSITORY: &str = "check_embedded_repository";

/// The modes an index entry may hold: a file, an executable, a link or a submodule.
const STAGED_MODES: [u32; 4] = [0o100644, 0o100755, 0o120000, 0o160000];
/// The mode of a gitlink.
const GITLINK: u32 = 0o160000;
/// The mode of a symbolic link.
const LINK: u32 = 0o120000;

/// One stage-0 index entry of an asked path: its mode, object and path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StagedEntry<'a> {
    pub mode: u32,
    pub oid: &'a str,
    pub path: &'a str,
}

/// The index entries of the asked paths, in git's order, and the asked paths with no
/// entry, which are staged deletions, in the asked order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged<'a> {
    pub entries: Vec<StagedEntry<'a>>,
    pub deleted: Vec<&'a str>,
}

/// The paths a change adds or changes, and those of them that are links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed<'a> {
    pub paths: Vec<&'a [u8]>,
    pub links: Vec<&'a [u8]>,
}

/// The NUL-ended fields of a listing: empty for empty input, else every field non-empty
/// and the last one ended. Inputs: the listing. Output: the fields, or
/// [`LISTING_INVALID`] or [`TOO_LARGE`].
fn fields(stdout: &[u8]) -> Result<Vec<&[u8]>, &'static str> {
    if stdout.len() > LISTING_BYTES_MAX {
        return Err(TOO_LARGE);
    }
    if stdout.is_empty() {
        return Ok(Vec::new());
    }
    let body = stdout.strip_suffix(b"\0").ok_or(LISTING_INVALID)?;
    let mut all = Vec::new();
    for field in body.split(|byte| *byte == 0) {
        if field.is_empty() {
            return Err(LISTING_INVALID);
        }
        if all.len() == FILES_MAX {
            return Err(TOO_LARGE);
        }
        all.push(field);
    }
    assert!(!all.is_empty() && all.len() <= FILES_MAX);
    Ok(all)
}

/// Reads an `ls-files -s -z -- <paths>` output for the asked paths: each record
/// `<mode> <oid> <stage>\t<path>`, NUL-ended. A path not asked for is skipped; an asked
/// path with a stage other than 0, or listed twice, is refused; an asked path with no
/// record is a staged deletion. Inputs: the output and at most [`STAGED_PATHS_MAX`] asked
/// paths. Output: the entries and deletions, or [`LISTING_INVALID`], [`TOO_LARGE`] or
/// [`STAGED_UNSUPPORTED`].
pub fn staged<'a>(stdout: &'a [u8], asked: &'a [String]) -> Result<Staged<'a>, &'static str> {
    if asked.len() > STAGED_PATHS_MAX {
        return Err(TOO_LARGE);
    }
    let mut entries: Vec<StagedEntry<'a>> = Vec::new();
    for record in fields(stdout)? {
        let tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or(LISTING_INVALID)?;
        let head = std::str::from_utf8(&record[..tab]).map_err(|_| LISTING_INVALID)?;
        let path = &record[tab + 1..];
        let [mode, oid, stage] = head.split(' ').collect::<Vec<_>>()[..] else {
            return Err(LISTING_INVALID);
        };
        let mode = u32::from_str_radix(mode, 8)
            .ok()
            .filter(|value| mode.len() == 6 && STAGED_MODES.contains(value))
            .ok_or(LISTING_INVALID)?;
        let oid = object(oid).map_err(|_| LISTING_INVALID)?;
        if !matches!(stage, "0" | "1" | "2" | "3") || path.is_empty() {
            return Err(LISTING_INVALID);
        }
        let Some(path) = asked.iter().find(|want| want.as_bytes() == path) else {
            continue;
        };
        let path = path.as_str();
        if stage != "0" || entries.iter().any(|entry| entry.path == path) {
            return Err(STAGED_UNSUPPORTED);
        }
        entries.push(StagedEntry { mode, oid, path });
    }
    let deleted: Vec<&str> = asked
        .iter()
        .map(String::as_str)
        .filter(|path| !entries.iter().any(|entry| entry.path == *path))
        .collect();
    assert!(entries.len() <= asked.len() && deleted.len() <= asked.len());
    Ok(Staged { entries, deleted })
}

/// Reads a `diff-index --name-only -z` output: each path NUL-ended and at most
/// [`PATH_BYTES_MAX`] bytes. Input: the output. Output: the paths, or
/// [`LISTING_INVALID`] or [`TOO_LARGE`].
pub fn names(stdout: &[u8]) -> Result<Vec<&[u8]>, &'static str> {
    let paths = fields(stdout)?;
    if paths.iter().any(|path| path.len() > PATH_BYTES_MAX) {
        return Err(TOO_LARGE);
    }
    Ok(paths)
}

/// The answer of a `diff-index --quiet` check. Input: its exit code. Output: true for 0
/// (the same), false for 1 (different), or [`GIT_FAILED`].
pub fn held(code: i32) -> Result<bool, &'static str> {
    match code {
        0 => Ok(true),
        1 => Ok(false),
        _ => Err(GIT_FAILED),
    }
}

/// The answer of an `ls-files --others` check, read up to its first byte. Inputs: the
/// output and the exit code. Output: true when git listed nothing, false when it listed
/// anything, or [`GIT_FAILED`] for a code other than 0.
pub fn untracked_none(stdout: &[u8], code: i32) -> Result<bool, &'static str> {
    if code != 0 {
        return Err(GIT_FAILED);
    }
    Ok(stdout.is_empty())
}

/// Reads a `diff-tree -r -z --raw --no-abbrev --no-renames --diff-filter=d` output: the
/// paths a change adds or changes and the links among them. A gitlink on the new side is
/// refused; a deletion, rename, copy or unmerged record is not what those words print and
/// is refused as malformed. Input: the output. Output: the paths, or
/// [`EMBEDDED_REPOSITORY`], [`LISTING_INVALID`] or [`TOO_LARGE`].
pub fn changed(stdout: &[u8]) -> Result<Changed<'_>, &'static str> {
    let records = raw(stdout).map_err(|code| {
        if code == RAW_TOO_LARGE {
            TOO_LARGE
        } else {
            LISTING_INVALID
        }
    })?;
    let mut paths = Vec::with_capacity(records.len());
    let mut links = Vec::new();
    for record in &records {
        if !matches!(
            record.status,
            Status::Added | Status::Modified | Status::TypeChanged
        ) {
            return Err(LISTING_INVALID);
        }
        if record.new_mode == GITLINK {
            return Err(EMBEDDED_REPOSITORY);
        }
        paths.push(record.path);
        if record.new_mode == LINK {
            links.push(record.path);
        }
    }
    assert!(links.len() <= paths.len() && paths.len() <= FILES_MAX);
    Ok(Changed { paths, links })
}

#[cfg(test)]
mod tests;
