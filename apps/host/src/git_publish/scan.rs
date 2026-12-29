//! The secret check over every byte a push would send: each file of each commit and each
//! commit message, read from the private copy of the objects. A finding names the path,
//! the line and the kind, never the text.

use std::collections::{BTreeMap, BTreeSet};

use sdk::generated::git_publish::{Finding, Scan};

use super::FAILED;
use super::commit::Work;

const PATH_INVALID: &str = "github_publish_path_invalid";
pub(super) const TOO_LARGE: &str = "github_publish_too_large";

const FILES_MAX: usize = 20_000;
pub(super) const BYTES_MAX: u64 = 200 << 20;
pub(super) const LISTING_BYTES_MAX: u64 = 16 << 20;
const PATH_BYTES_MAX: usize = 1024;
const FINDINGS_MAX: usize = 64;
const FILE_FINDINGS_MAX: usize = 20;
const TOKEN_BODY_MIN: usize = 16;
const NAMED_VALUE_MIN: usize = 8;

const PREFIXES: [&str; 14] = [
    "sk-",
    "sk_",
    "pk_",
    "rk_",
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "glpat-",
    "AKIA",
    "ASIA",
    "eyJ",
];
const KEY_ENDS: [&str; 14] = [
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "apikey",
    "privatekey",
    "secretkey",
    "accesskey",
    "credential",
    "credentials",
    "_pass",
    "_pwd",
    "_key",
];
const KEY_NAMES: [&str; 2] = ["pass", "pwd"];
const SETTINGS_NAMES: [&str; 6] = [
    ".env",
    ".npmrc",
    ".pypirc",
    ".netrc",
    ".pgpass",
    "credentials",
];
const SETTINGS_EXTENSIONS: [&str; 9] = [
    ".env",
    ".properties",
    ".ini",
    ".cfg",
    ".conf",
    ".toml",
    ".yaml",
    ".yml",
    ".json",
];
const PLACEHOLDERS: [&str; 6] = [
    "changeit",
    "password",
    "undefined",
    "notasecret",
    "secretkey",
    "yoursecret",
];

/// The findings so far, cut at the wire's bound.
#[derive(Default)]
struct Found {
    lines: BTreeSet<(String, u32, &'static str)>,
    more: bool,
}

impl Found {
    fn scan(&mut self, path: &str, bytes: &[u8]) {
        let settings = settings_file(path);
        let wide = wide_text(bytes);
        let bytes = wide.as_deref().map_or(bytes, str::as_bytes);
        let mut mine = 0;
        for (number, line) in (1_u32..).zip(bytes.split(|byte| *byte == b'\n')) {
            let line = String::from_utf8_lossy(line);
            let Some(kind) = kind(&line, settings) else {
                continue;
            };
            if mine == FILE_FINDINGS_MAX || self.lines.len() == FINDINGS_MAX {
                self.more = true;
                return;
            }
            self.lines.insert((path.to_owned(), number, kind));
            mine += 1;
        }
    }

    fn reply(self) -> Scan {
        assert!(self.lines.len() <= FINDINGS_MAX);
        Scan {
            findings: self
                .lines
                .into_iter()
                .map(|(path, line, kind)| Finding {
                    path,
                    line,
                    kind: kind.to_owned(),
                })
                .collect(),
            more: self.more,
        }
    }
}

/// The text of a file that starts with a UTF-16 byte order mark.
fn wide_text(bytes: &[u8]) -> Option<String> {
    let unit: fn([u8; 2]) -> u16 = match bytes {
        [0xff, 0xfe, ..] => u16::from_le_bytes,
        [0xfe, 0xff, ..] => u16::from_be_bytes,
        _ => return None,
    };
    let units = bytes[2..].as_chunks::<2>().0.iter().map(|pair| unit(*pair));
    Some(
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
    )
}

fn kind(line: &str, settings: bool) -> Option<&'static str> {
    if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----") {
        Some("private_key")
    } else if token(line) {
        Some("token")
    } else {
        (settings && named_value(line)).then_some("named_value")
    }
}

/// Whether a line holds a run that starts with a known token prefix and goes on as a
/// generated token does, with a digit and an uppercase letter.
fn token(line: &str) -> bool {
    let name = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
    let bytes = line.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        if !name(bytes[start]) {
            start += 1;
            continue;
        }
        let end = start
            + bytes[start..]
                .iter()
                .take_while(|byte| name(**byte))
                .count();
        let run = &line[start..end];
        let found = PREFIXES.iter().any(|prefix| {
            run.strip_prefix(prefix).is_some_and(|body| {
                body.len() >= TOKEN_BODY_MIN
                    && body.bytes().any(|byte| byte.is_ascii_digit())
                    && body.bytes().any(|byte| byte.is_ascii_uppercase())
                    && (*prefix != "eyJ" || line[end..].starts_with(".eyJ"))
            })
        });
        if found {
            return true;
        }
        start = end;
    }
    false
}

fn settings_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    SETTINGS_NAMES.contains(&name.as_str())
        || name.starts_with(".env.")
        || SETTINGS_EXTENSIONS
            .iter()
            .any(|extension| name.ends_with(extension))
}

/// Whether a settings line gives a credential-named key a literal value.
fn named_value(line: &str) -> bool {
    let trimmed = line.trim_start();
    let trimmed = trimmed.strip_prefix("export ").unwrap_or(trimmed);
    if trimmed.starts_with(['#', ';', '!']) {
        return false;
    }
    for (at, separator) in trimmed.match_indices(['=', ':']) {
        let key = trimmed[..at].trim_end().trim_end_matches(['"', '\'']);
        let start = key
            .bytes()
            .rposition(|byte| !(byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'))
            .map_or(0, |at| at + 1);
        let name = key[start..].to_ascii_lowercase().replace('-', "_");
        let credential = KEY_NAMES.contains(&name.as_str())
            || KEY_ENDS.iter().any(|ending| name.ends_with(ending));
        if credential && literal(&trimmed[at + separator.len()..]) {
            return true;
        }
    }
    false
}

/// Whether a value is a literal secret: long enough, no placeholder or reference, and not
/// a plain lowercase word, name or path.
fn literal(rest: &str) -> bool {
    let rest = rest.trim_start();
    let value = match rest.chars().next() {
        Some(quote @ ('"' | '\'')) => rest[1..].split(quote).next().unwrap_or(""),
        _ => rest
            .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .next()
            .unwrap_or(""),
    };
    let lower = value.to_ascii_lowercase();
    let placeholder = value.starts_with(['$', '%', '<', '{', '[', '!', '*'])
        || ["your", "process.env", "os.environ", "env("]
            .iter()
            .any(|start| lower.starts_with(start))
        || [
            "example",
            "changeme",
            "change_me",
            "placeholder",
            "redacted",
        ]
        .iter()
        .any(|word| lower.contains(word))
        || PLACEHOLDERS.contains(&lower.as_str())
        || value
            .bytes()
            .all(|byte| matches!(byte, b'x' | b'X' | b'*' | b'.' | b'-' | b'_' | b'0'));
    if value.len() < NAMED_VALUE_MIN || placeholder {
        return false;
    }
    let digit = value.bytes().any(|byte| byte.is_ascii_digit());
    let mixed = value.bytes().any(|byte| byte.is_ascii_uppercase())
        && value.bytes().any(|byte| byte.is_ascii_lowercase());
    let symbol = value
        .bytes()
        .any(|byte| !byte.is_ascii_alphanumeric() && !matches!(byte, b'_' | b'-' | b'.' | b'/'));
    digit || mixed || symbol
}

/// Every path each blob has had in any commit, as `log --raw -z` lists them.
fn blobs(listed: &[u8]) -> Result<BTreeMap<String, BTreeSet<String>>, &'static str> {
    let mut all: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut fields = listed.split(|byte| *byte == 0);
    while let Some(field) = fields.next() {
        let start = field.iter().position(|byte| *byte != b'\n');
        let field = &field[start.unwrap_or(field.len())..];
        if field.is_empty() {
            continue;
        }
        let meta = std::str::from_utf8(field)
            .ok()
            .and_then(|meta| meta.strip_prefix(':'))
            .ok_or(FAILED)?;
        let mut words = meta.split(' ');
        let (mode, id) = (words.nth(1), words.nth(1));
        let (mode, id) = mode.zip(id).ok_or(FAILED)?;
        let path = fields.next().ok_or(FAILED)?;
        if mode == "160000" || id.bytes().all(|byte| byte == b'0') {
            continue;
        }
        let path = std::str::from_utf8(path)
            .ok()
            .filter(|path| path.len() <= PATH_BYTES_MAX)
            .ok_or(PATH_INVALID)?;
        all.entry(id.to_owned())
            .or_default()
            .insert(path.to_owned());
    }
    Ok(all)
}

/// Scans everything the commit reaches. Inputs: the work, whose private copy holds exactly
/// those objects, the commit and its tree. Output: the findings, or the refusal, with
/// nothing passed over: a blob git cannot give in full fails the whole scan.
pub(super) fn scan(work: &Work<'_>, commit: &str, tree: &str) -> Result<Scan, &'static str> {
    let files = work.read(
        &["ls-tree", "-r", "-z", "--full-tree", "--name-only", tree],
        &[],
    )?;
    if files.iter().filter(|byte| **byte == 0).count() > FILES_MAX {
        return Err(TOO_LARGE);
    }
    let listed = work.read(
        &[
            "log",
            "--raw",
            "-z",
            "--no-renames",
            "--no-abbrev",
            "--root",
            "-m",
            "--format=",
            commit,
            "--",
        ],
        &[],
    )?;
    let blobs = blobs(&listed)?;
    let held = work.read(
        &[
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objecttype) %(objectname)",
        ],
        &[],
    )?;
    let unread = String::from_utf8_lossy(&held)
        .lines()
        .filter_map(|line| line.strip_prefix("blob "))
        .any(|id| !blobs.contains_key(id));
    if unread {
        return Err(FAILED);
    }
    let mut found = Found::default();

    let messages = work.read(
        &[
            "log",
            "--format=%H%x00%an <%ae>%n%cn <%ce>%n%B%x00",
            commit,
            "--",
        ],
        &[],
    )?;
    let mut fields = messages.split(|byte| *byte == 0);
    while let (Some(id), Some(message)) = (fields.next(), fields.next()) {
        let id = String::from_utf8_lossy(id);
        let id = id.trim_start();
        found.scan(&format!("commit {}", &id[..id.len().min(12)]), message);
    }

    let asked: Vec<u8> = blobs
        .keys()
        .flat_map(|id| format!("{id}\n").into_bytes())
        .collect();
    let given = work.read(&["cat-file", "--batch"], &asked)?;
    let mut rest = given.as_slice();
    for (id, paths) in &blobs {
        let end = rest.iter().position(|byte| *byte == b'\n').ok_or(FAILED)?;
        let header = std::str::from_utf8(&rest[..end]).map_err(|_| FAILED)?;
        let size: usize = header
            .strip_prefix(id.as_str())
            .and_then(|header| header.strip_prefix(" blob "))
            .and_then(|size| size.parse().ok())
            .ok_or(FAILED)?;
        rest = &rest[end + 1..];
        if rest.get(size) != Some(&b'\n') {
            return Err(FAILED);
        }
        for path in paths {
            found.scan(path, &rest[..size]);
        }
        rest = &rest[size + 1..];
    }
    if !rest.is_empty() {
        return Err(FAILED);
    }
    Ok(found.reply())
}
