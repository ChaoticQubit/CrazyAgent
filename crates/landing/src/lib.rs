#![forbid(unsafe_code)]

pub mod diff;
pub mod write;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// A caller value starts with `-`, so git could read it as an option.
pub const OPTION_SHAPED: &str = "landing_value_option_shaped";
/// A branch name git refuses, an empty one or one over [`BRANCH_BYTES_MAX`].
pub const BRANCH_INVALID: &str = "landing_branch_invalid";
/// A commit that is not 40 or 64 lower-case hex.
pub const COMMIT_INVALID: &str = "landing_commit_invalid";
/// A path that is relative, climbs, holds a `.` component or a NUL, or is too long.
pub const PATH_INVALID: &str = "landing_path_invalid";
/// A skip list that is empty or longer than [`SKIP_PATHS_MAX`].
pub const TOO_MANY: &str = "landing_too_many";
/// A `worktree list --porcelain -z` output that is not well formed.
pub const LISTING_INVALID: &str = "landing_listing_invalid";
/// A `worktree list --porcelain -z` output over its byte or entry bound.
pub const LISTING_TOO_LARGE: &str = "landing_listing_too_large";

/// The most bytes of a branch name.
pub const BRANCH_BYTES_MAX: usize = 255;
/// The most bytes of a path.
pub const PATH_BYTES_MAX: usize = 4096;
/// The most paths one skip list names.
pub const SKIP_PATHS_MAX: usize = 64;
/// The most bytes of a worktree listing.
pub const LISTING_BYTES_MAX: usize = 8 * 1024 * 1024;
/// The most entries of a worktree listing.
pub const LISTING_ENTRIES_MAX: usize = 512;

/// The fixed settings every git starts with before its own words: no replace objects,
/// optional locks or lazy fetch, no hooks, fsmonitor, pager, submodule recursion,
/// transport, signature program, attributes file or background maintenance.
const SETTINGS: [&str; 13] = [
    "core.fsmonitor=false",
    "core.pager=cat",
    "submodule.recurse=false",
    "protocol.allow=never",
    "gpg.program=",
    "gpg.x509.program=",
    "gpg.ssh.program=",
    "log.showSignature=false",
    "core.attributesFile=",
    "gc.auto=0",
    "maintenance.auto=false",
    "core.commitGraph=false",
    "advice.graftFileDeprecated=false",
];

/// The repository every verb runs in and the value its hook folder, signature programs
/// and attributes file are set to, which git cannot start or read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefix {
    pub repo: PathBuf,
    pub none: String,
}

/// The metadata folder and the folder of one leased worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub gitdir: PathBuf,
    pub path: PathBuf,
}

/// One git command the landing plugin runs, with its caller values typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    Toplevel,
    ConfigList,
    ConfigWorktreeOn,
    Head,
    BranchRefs {
        branch: String,
    },
    BranchCommit {
        branch: String,
    },
    Add {
        branch: String,
        path: PathBuf,
        commit: String,
    },
    TreeList {
        commit: String,
    },
    CatFileBatch,
    List,
    ReadTree {
        lease: Lease,
        commit: String,
    },
    SkipWorktree {
        lease: Lease,
        paths: Vec<String>,
    },
    Refresh {
        lease: Lease,
    },
    DiffFiles {
        lease: Lease,
    },
}

/// One worktree of a `worktree list --porcelain -z` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    pub locked: bool,
    pub prunable: bool,
}

/// Builds the argv of one verb: the fixed prefix, the lease's own settings for a
/// lease-scoped verb, the verb's fixed words, then its checked caller values. Every caller
/// value is refused when it starts with `-` before any other check. Inputs: the prefix and
/// the verb. Output: the words after the program, or the refusal code.
pub fn argv(prefix: &Prefix, verb: &Verb) -> Result<Vec<OsString>, &'static str> {
    if values(prefix, verb)
        .iter()
        .any(|value| value.first() == Some(&b'-'))
    {
        return Err(OPTION_SHAPED);
    }
    let repo = text_path(&prefix.repo)?;
    no_program(&prefix.none)?;
    let mut words: Vec<String> = vec![
        "--no-replace-objects".into(),
        "--no-optional-locks".into(),
        "--no-lazy-fetch".into(),
        "-c".into(),
        format!("core.hooksPath={}", prefix.none),
    ];
    for setting in SETTINGS {
        words.push("-c".into());
        let named = if setting.ends_with('=') {
            format!("{setting}{}", prefix.none)
        } else {
            setting.to_owned()
        };
        words.push(named);
    }
    let git_dir = text_path(&prefix.repo.join(".git"))?;
    words.extend(["--git-dir".into(), git_dir, "--work-tree".into(), repo]);
    let tail: Vec<String> = match verb {
        Verb::Toplevel => fixed(&["rev-parse", "--show-toplevel"]),
        Verb::ConfigList => fixed(&["config", "--local", "--no-includes", "--null", "--list"]),
        Verb::ConfigWorktreeOn => {
            fixed(&["config", "--local", "extensions.worktreeConfig", "true"])
        }
        Verb::Head => fixed(&["rev-parse", "--verify", "HEAD^{commit}"]),
        Verb::BranchRefs { branch } => {
            let mut tail = fixed(&["for-each-ref", "--format=%(refname)"]);
            tail.push(format!("refs/heads/{}", branch_name(branch)?));
            tail
        }
        Verb::BranchCommit { branch } => {
            let mut tail = fixed(&["rev-parse", "--verify", "--end-of-options"]);
            tail.push(format!("refs/heads/{}^{{commit}}", branch_name(branch)?));
            tail
        }
        Verb::Add {
            branch,
            path,
            commit,
        } => {
            let branch = branch_name(branch)?.to_owned();
            let path = text_path(path)?;
            let commit = object(commit)?.to_owned();
            let mut tail = fixed(&["worktree", "add", "--no-checkout", "-b"]);
            tail.extend([branch, "--".into(), path, commit]);
            tail
        }
        Verb::TreeList { commit } => {
            let mut tail = fixed(&["ls-tree", "-r", "-z", "-l"]);
            tail.push(object(commit)?.to_owned());
            tail
        }
        Verb::CatFileBatch => fixed(&["cat-file", "--batch"]),
        Verb::List => fixed(&["worktree", "list", "--porcelain", "-z"]),
        Verb::ReadTree { lease, commit } => {
            words.extend(scoped(lease)?);
            vec!["read-tree".into(), object(commit)?.to_owned()]
        }
        Verb::SkipWorktree { lease, paths } => {
            words.extend(scoped(lease)?);
            if paths.is_empty() || paths.len() > SKIP_PATHS_MAX {
                return Err(TOO_MANY);
            }
            let mut tail = fixed(&["update-index", "--skip-worktree", "--"]);
            for path in paths {
                tail.push(inside(path)?.to_owned());
            }
            tail
        }
        Verb::Refresh { lease } => {
            words.extend(scoped(lease)?);
            fixed(&["update-index", "-q", "--refresh"])
        }
        Verb::DiffFiles { lease } => {
            words.extend(scoped(lease)?);
            fixed(&["diff-files", "--name-only", "-z"])
        }
    };
    words.extend(tail);
    assert!(words.len() <= 50 + SKIP_PATHS_MAX);
    assert!(
        !words
            .iter()
            .any(|word| word == "prune" || word == "--force")
    );
    Ok(words.into_iter().map(OsString::from).collect())
}

/// Every caller value of a prefix and a verb, as bytes. Inputs: the prefix and the verb.
/// Output: the values.
fn values<'a>(prefix: &'a Prefix, verb: &'a Verb) -> Vec<&'a [u8]> {
    let path = |path: &'a Path| path.as_os_str().as_encoded_bytes();
    let lease = |lease: &'a Lease| [path(&lease.gitdir), path(&lease.path)];
    let mut all = vec![path(&prefix.repo), prefix.none.as_bytes()];
    match verb {
        Verb::Toplevel
        | Verb::ConfigList
        | Verb::ConfigWorktreeOn
        | Verb::Head
        | Verb::CatFileBatch
        | Verb::List => {}
        Verb::BranchRefs { branch } | Verb::BranchCommit { branch } => {
            all.push(branch.as_bytes());
        }
        Verb::Add {
            branch,
            path: at,
            commit,
        } => all.extend([branch.as_bytes(), path(at), commit.as_bytes()]),
        Verb::TreeList { commit } => all.push(commit.as_bytes()),
        Verb::ReadTree {
            lease: held,
            commit,
        } => {
            all.extend(lease(held));
            all.push(commit.as_bytes());
        }
        Verb::SkipWorktree { lease: held, paths } => {
            all.extend(lease(held));
            all.extend(paths.iter().map(String::as_bytes));
        }
        Verb::Refresh { lease: held } | Verb::DiffFiles { lease: held } => {
            all.extend(lease(held));
        }
    }
    all
}

/// Owned copies of fixed words. Input: the words. Output: the copies.
fn fixed(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// The settings a lease-scoped verb adds: path checks git applies on case-folding folders,
/// and the lease's metadata folder, work tree and working folder. Input: the lease.
/// Output: the words, or [`PATH_INVALID`].
fn scoped(lease: &Lease) -> Result<Vec<String>, &'static str> {
    let gitdir = text_path(&lease.gitdir)?;
    let path = text_path(&lease.path)?;
    Ok(vec![
        "-c".into(),
        "core.protectHFS=true".into(),
        "-c".into(),
        "core.protectNTFS=true".into(),
        "--git-dir".into(),
        gitdir,
        "--work-tree".into(),
        path.clone(),
        "-C".into(),
        path,
    ])
}

/// An absolute path as text with no `.` or `..` component, no NUL and at most
/// [`PATH_BYTES_MAX`] bytes. Input: the path. Output: the text, or [`PATH_INVALID`].
fn text_path(path: &Path) -> Result<String, &'static str> {
    let text = path.to_str().ok_or(PATH_INVALID)?;
    let plain = !text.is_empty()
        && text.len() <= PATH_BYTES_MAX
        && !text.contains('\0')
        && path.is_absolute()
        && !text
            .split(['/', '\\'])
            .any(|part| part == "." || part == "..");
    plain.then(|| text.to_owned()).ok_or(PATH_INVALID)
}

/// A path relative to the work tree that stays inside it. Input: the path. Output: the
/// path, or [`PATH_INVALID`].
fn inside(path: &str) -> Result<&str, &'static str> {
    let plain = !path.is_empty()
        && path.len() <= PATH_BYTES_MAX
        && !path.contains('\0')
        && !path.starts_with(['/', '\\'])
        && !Path::new(path).is_absolute()
        && !path
            .split(['/', '\\'])
            .any(|part| part == "." || part == "..");
    plain.then_some(path).ok_or(PATH_INVALID)
}

/// The value git cannot start or read: `/dev/null`, or a Windows `<letter>:/` folder path
/// of plain parts ending in `crazyagent-none`. Input: the value. Output: nothing, or
/// [`PATH_INVALID`].
fn no_program(none: &str) -> Result<(), &'static str> {
    if none == "/dev/null" {
        return Ok(());
    }
    let bytes = none.as_bytes();
    let lettered =
        bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/';
    let parts_plain = none.get(3..).is_some_and(|rest| {
        rest.ends_with("/crazyagent-none")
            && rest.split('/').all(|part| {
                !part.is_empty()
                    && part != "."
                    && part != ".."
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
            })
    });
    (lettered && parts_plain && none.len() <= PATH_BYTES_MAX)
        .then_some(())
        .ok_or(PATH_INVALID)
}

/// A branch name git accepts after `refs/heads/`, by the rules of `git check-ref-format`:
/// not empty, not `@`, at most [`BRANCH_BYTES_MAX`] bytes, no control byte, space or any of
/// `~^:?*[\`, no `..` or `@{`, no trailing `.`, and no empty component or one starting with
/// `.` or ending in `.lock`. Input: the name. Output: the name, or [`BRANCH_INVALID`].
fn branch_name(name: &str) -> Result<&str, &'static str> {
    let plain = !name.is_empty()
        && name.len() <= BRANCH_BYTES_MAX
        && name != "@"
        && !name.starts_with('-')
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name
            .bytes()
            .any(|byte| byte < 0x20 || byte == 0x7f || b" ~^:?*[\\".contains(&byte))
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"));
    plain.then_some(name).ok_or(BRANCH_INVALID)
}

/// A full object id: 40 or 64 lower-case hex. Input: the text. Output: the text, or
/// [`COMMIT_INVALID`].
fn object(commit: &str) -> Result<&str, &'static str> {
    let plain = matches!(commit.len(), 40 | 64)
        && commit
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    plain.then_some(commit).ok_or(COMMIT_INVALID)
}

/// Reads a `worktree list --porcelain -z` output: records of NUL-ended fields, each record
/// ended by an empty field and opened by `worktree <absolute path>`. A known label with a
/// bad value is refused; a label this parser does not know is skipped and still counts in
/// the bounds. Input: the output. Output: the entries, or [`LISTING_INVALID`] or
/// [`LISTING_TOO_LARGE`].
pub fn listing(bytes: &[u8]) -> Result<Vec<Entry>, &'static str> {
    if bytes.len() > LISTING_BYTES_MAX {
        return Err(LISTING_TOO_LARGE);
    }
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let body = bytes.strip_suffix(b"\0\0").ok_or(LISTING_INVALID)?;
    let mut entries = Vec::new();
    for record in body
        .split(|byte| *byte == 0)
        .collect::<Vec<_>>()
        .split(|field| field.is_empty())
    {
        if entries.len() == LISTING_ENTRIES_MAX {
            return Err(LISTING_TOO_LARGE);
        }
        entries.push(entry(record)?);
    }
    assert!(entries.len() <= LISTING_ENTRIES_MAX);
    Ok(entries)
}

/// One record of a worktree listing. Input: its fields. Output: the entry, or
/// [`LISTING_INVALID`].
fn entry(fields: &[&[u8]]) -> Result<Entry, &'static str> {
    let (first, rest) = fields.split_first().ok_or(LISTING_INVALID)?;
    let first = std::str::from_utf8(first).map_err(|_| LISTING_INVALID)?;
    let path = first.strip_prefix("worktree ").ok_or(LISTING_INVALID)?;
    let path = text_path(Path::new(path)).map_err(|_| LISTING_INVALID)?;
    let mut found = Entry {
        path: PathBuf::from(path),
        head: None,
        branch: None,
        detached: false,
        bare: false,
        locked: false,
        prunable: false,
    };
    for field in rest {
        let field = std::str::from_utf8(field).map_err(|_| LISTING_INVALID)?;
        let (label, value) = match field.split_once(' ') {
            Some((label, value)) => (label, Some(value)),
            None => (field, None),
        };
        match (label, value) {
            ("", _) | ("worktree", _) => return Err(LISTING_INVALID),
            ("HEAD", Some(value)) => {
                found.head = Some(object(value).map_err(|_| LISTING_INVALID)?.to_owned());
            }
            ("branch", Some(value)) => {
                let name = value.strip_prefix("refs/heads/").ok_or(LISTING_INVALID)?;
                let name = branch_name(name).map_err(|_| LISTING_INVALID)?;
                found.branch = Some(name.to_owned());
            }
            ("detached", None) => found.detached = true,
            ("bare", None) => found.bare = true,
            ("locked", _) => found.locked = true,
            ("prunable", _) => found.prunable = true,
            ("HEAD" | "branch" | "detached" | "bare", _) => return Err(LISTING_INVALID),
            _ => {}
        }
    }
    Ok(found)
}

/// Reads a `rev-parse --verify` output: one full object id and a newline. Input: the
/// output. Output: the id, or [`COMMIT_INVALID`].
pub fn object_id(bytes: &[u8]) -> Result<String, &'static str> {
    let line = one_line(bytes).ok_or(COMMIT_INVALID)?;
    Ok(object(line)?.to_owned())
}

/// Reads a `rev-parse --show-toplevel` output: one absolute folder and a newline. Input:
/// the output. Output: the folder, or [`PATH_INVALID`].
pub fn toplevel(bytes: &[u8]) -> Result<PathBuf, &'static str> {
    let line = one_line(bytes).ok_or(PATH_INVALID)?;
    Ok(PathBuf::from(text_path(Path::new(line))?))
}

/// The one line of an output that ends in its only newline. Input: the output. Output:
/// the line, or none.
fn one_line(bytes: &[u8]) -> Option<&str> {
    let line = std::str::from_utf8(bytes.strip_suffix(b"\n")?).ok()?;
    (!line.contains('\n')).then_some(line)
}

#[cfg(test)]
mod tests;
