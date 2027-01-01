use crate::diff::FILES_MAX;
use crate::{LISTING_BYTES_MAX, OPTION_SHAPED, PATH_BYTES_MAX, TOO_MANY, Verb, inside, object};

/// How git ends once it staged a whole working copy but for what it could not.
pub const STAGED_PARTLY: i32 = 1;

/// The words of a verb that stages a working copy, after those that say which copy. Input: the verb.
/// Output: the words, none for any other verb.
pub(crate) fn staging(verb: &Verb) -> Vec<String> {
    let Verb::StageAll {
        packed, eol, whole, ..
    } = verb
    else {
        return Vec::new();
    };
    let mut words = Vec::new();
    if *packed {
        words.extend(["-c", "core.bigFileThreshold=1"].map(str::to_owned));
    }
    words.extend(["-c".to_owned(), format!("core.safecrlf={eol}")]);
    words.extend(["add", "--no-warn-embedded-repo", "-A"].map(str::to_owned));
    if *whole {
        words.extend(["--sparse", "--ignore-errors"].map(str::to_owned));
    }
    words
}

/// The most bytes of a commit message.
pub const MESSAGE_BYTES_MAX: usize = 4096;

/// A commit message that is empty, too long or holds a NUL.
pub const MESSAGE_INVALID: &str = "landing_message_invalid";
/// An index entry mode git does not stage, other than 0 for a removal.
pub const MODE_INVALID: &str = "landing_mode_invalid";
/// A `merge-tree --write-tree -z --name-only` output, with its exit code, that is not well
/// formed.
pub const MERGE_TREE_INVALID: &str = "merge_tree_invalid";
/// A `merge-tree` output over its byte, path or conflict bound.
pub const MERGE_TREE_TOO_LARGE: &str = "merge_tree_too_large";
/// A `check-attr -z` output that is not well formed.
pub const ATTR_INVALID: &str = "write_attr_invalid";
/// A `check-attr -z` output over its byte bound.
pub const ATTR_TOO_LARGE: &str = "write_attr_too_large";

/// The `merge` attribute values git merges with its own code, which run no program.
const BUILT_IN_MERGES: [&str; 6] = ["unspecified", "unset", "set", "text", "binary", "union"];

/// The modes an index entry may stage: a file, an executable, a link or a submodule.
const MODES: [u32; 4] = [0o100644, 0o100755, 0o120000, 0o160000];

/// One entry `update-index --index-info` stages: its mode, 0 to remove the path, its
/// object and its path inside the work tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    pub mode: u32,
    pub oid: String,
    pub path: String,
}

/// A `merge-tree` result: the merged tree, whether git found a conflict, and the paths
/// that conflict, in git's order; a conflict may name no path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged<'a> {
    pub tree: &'a str,
    pub conflict: bool,
    pub conflicts: Vec<&'a [u8]>,
}

/// The bytes `commit-tree` reads on stdin: the message and one line end. Input: the
/// message. Output: the bytes, or [`MESSAGE_INVALID`] for an empty or blank message, one
/// over [`MESSAGE_BYTES_MAX`] bytes or one holding a NUL.
pub fn message(text: &str) -> Result<Vec<u8>, &'static str> {
    if text.trim().is_empty() || text.len() > MESSAGE_BYTES_MAX || text.contains('\0') {
        return Err(MESSAGE_INVALID);
    }
    let mut bytes = Vec::with_capacity(text.len() + 1);
    bytes.extend_from_slice(text.as_bytes());
    bytes.push(b'\n');
    assert!(bytes.len() <= MESSAGE_BYTES_MAX + 1);
    Ok(bytes)
}

/// The bytes `update-index -z --index-info` reads on stdin: `<mode> <oid>\t<path>` per
/// entry, each ended by a NUL. Input: the entries. Output: the bytes, or the refusal for
/// an empty or oversize list, an option-shaped or escaping path, a short object or a mode
/// git does not stage.
pub fn index_info(entries: &[IndexEntry]) -> Result<Vec<u8>, &'static str> {
    if entries.is_empty() || entries.len() > FILES_MAX {
        return Err(TOO_MANY);
    }
    let mut bytes = Vec::new();
    for entry in entries {
        if entry.path.starts_with('-') {
            return Err(OPTION_SHAPED);
        }
        let path = inside(&entry.path)?;
        let oid = object(&entry.oid)?;
        if entry.mode != 0 && !MODES.contains(&entry.mode) {
            return Err(MODE_INVALID);
        }
        bytes.extend_from_slice(format!("{:06o} {oid}\t{path}\0", entry.mode).as_bytes());
    }
    assert_eq!(
        bytes.iter().filter(|byte| **byte == 0).count(),
        entries.len()
    );
    Ok(bytes)
}

/// The bytes `check-attr -z --stdin` reads: each path ended by a NUL. Input: the paths.
/// Output: the bytes, or the refusal for an empty or oversize list or an option-shaped or
/// escaping path.
pub fn attr_paths(paths: &[String]) -> Result<Vec<u8>, &'static str> {
    if paths.is_empty() || paths.len() > FILES_MAX {
        return Err(TOO_MANY);
    }
    let mut bytes = Vec::new();
    for path in paths {
        if path.starts_with('-') {
            return Err(OPTION_SHAPED);
        }
        bytes.extend_from_slice(inside(path)?.as_bytes());
        bytes.push(0);
    }
    assert_eq!(bytes.iter().filter(|byte| **byte == 0).count(), paths.len());
    Ok(bytes)
}

/// Reads a `merge-tree --write-tree -z --name-only --no-messages` output with its exit
/// code: the tree, then each conflicting path, NUL-ended, empty fields only at the end.
/// Code 1 is a conflict, with or without paths; code 0 names none. Inputs: the output and the code. Output:
/// the result, or [`MERGE_TREE_INVALID`] or [`MERGE_TREE_TOO_LARGE`].
pub fn merged(stdout: &[u8], code: i32) -> Result<Merged<'_>, &'static str> {
    if stdout.len() > LISTING_BYTES_MAX {
        return Err(MERGE_TREE_TOO_LARGE);
    }
    if !matches!(code, 0 | 1) {
        return Err(MERGE_TREE_INVALID);
    }
    let mut fields = stdout.split(|byte| *byte == 0);
    let first = fields.next().unwrap_or_default();
    let tree = std::str::from_utf8(first).map_err(|_| MERGE_TREE_INVALID)?;
    let tree = object(tree).map_err(|_| MERGE_TREE_INVALID)?;
    let mut conflicts = Vec::new();
    let mut ended = false;
    for field in fields {
        if field.is_empty() {
            ended = true;
            continue;
        }
        if ended {
            return Err(MERGE_TREE_INVALID);
        }
        if conflicts.len() == FILES_MAX || field.len() > PATH_BYTES_MAX {
            return Err(MERGE_TREE_TOO_LARGE);
        }
        conflicts.push(field);
    }
    if code == 0 && !conflicts.is_empty() {
        return Err(MERGE_TREE_INVALID);
    }
    assert!(conflicts.len() <= FILES_MAX);
    Ok(Merged {
        tree,
        conflict: code == 1,
        conflicts,
    })
}

/// Reads a `check-attr -z --stdin <...> filter merge` output, NUL-ended triples of path,
/// attribute and value, and says whether any path has a filter set or a merge driver that
/// is not one of git's own. Anything else in the output is refused, never skipped.
/// Input: the output. Output: whether a program is configured, or [`ATTR_INVALID`] or
/// [`ATTR_TOO_LARGE`].
pub fn configured(stdout: &[u8]) -> Result<bool, &'static str> {
    if stdout.len() > LISTING_BYTES_MAX {
        return Err(ATTR_TOO_LARGE);
    }
    if stdout.is_empty() {
        return Ok(false);
    }
    let body = stdout.strip_suffix(b"\0").ok_or(ATTR_INVALID)?;
    let fields: Vec<&[u8]> = body.split(|byte| *byte == 0).collect();
    let (triples, rest) = fields.as_chunks::<3>();
    if !rest.is_empty() {
        return Err(ATTR_INVALID);
    }
    let mut found = false;
    for [path, attribute, value] in triples {
        let value = std::str::from_utf8(value).map_err(|_| ATTR_INVALID)?;
        if path.is_empty() || value.is_empty() {
            return Err(ATTR_INVALID);
        }
        found |= match *attribute {
            b"filter" => !matches!(value, "unspecified" | "unset"),
            b"merge" => !BUILT_IN_MERGES.contains(&value),
            _ => return Err(ATTR_INVALID),
        };
    }
    Ok(found)
}

#[cfg(test)]
mod tests;
