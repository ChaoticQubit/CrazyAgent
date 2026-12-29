//! What a secret looks like, in one line, in a whole file and in a name. Contents are read as
//! they are and, when they hold a zero byte, as UTF-16 of either byte order as well, so no
//! mark or header a file carries decides what is looked at.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::io::{BufRead, Read as _, Seek};
use std::ops::Range;

use super::FAILED;

/// The most findings one file gives.
pub(super) const FILE_FINDINGS_MAX: usize = 20;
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

const PLACEHOLDER_STARTS: [&str; 4] = ["your", "process.env", "os.environ", "env("];
const PLACEHOLDER_WORDS: [&str; 5] = [
    "example",
    "changeme",
    "change_me",
    "placeholder",
    "redacted",
];

pub(super) const NAMED_VALUE: &str = "named_value";

/// How many bytes are looked at between two looks at the clock.
const STRIDE: usize = 1 << 20;
/// The longest run of characters outside ASCII kept of one line of UTF-16.
const FOREIGN_MAX: usize = 64;

/// The clock of a long look: it gives the reason to give up once every [`STRIDE`] bytes.
pub(super) struct Pace<'a> {
    give_up: &'a dyn Fn() -> Option<&'static str>,
    left: Cell<usize>,
}

impl<'a> Pace<'a> {
    pub(super) fn new(give_up: &'a dyn Fn() -> Option<&'static str>) -> Self {
        Self {
            give_up,
            left: Cell::new(0),
        }
    }

    /// Counts bytes looked at. Output: done, or the reason to give up.
    pub(super) fn step(&self, bytes: usize) -> Result<(), &'static str> {
        if let Some(left) = self.left.get().checked_sub(bytes) {
            self.left.set(left);
            return Ok(());
        }
        self.left.set(STRIDE);
        (self.give_up)().map_or(Ok(()), Err)
    }
}

/// The lines of one content that hold a secret, each with its kind, cut past the bound.
#[derive(Default)]
pub(super) struct Hits {
    pub lines: BTreeSet<(u32, &'static str)>,
    pub more: bool,
}

impl Hits {
    fn look(
        &mut self,
        number: u32,
        line: &str,
        settings: bool,
        pace: &Pace<'_>,
    ) -> Result<(), &'static str> {
        if let Some(kind) = kind(line, settings, pace)? {
            if self.lines.len() < FILE_FINDINGS_MAX {
                self.lines.insert((number, kind));
            } else if !self.lines.contains(&(number, kind)) {
                self.more = true;
            }
        }
        Ok(())
    }
}

/// Looks through the next `size` bytes and leaves the reader after them. Inputs: the reader,
/// the size, whether a file of settings has these bytes and the clock. Output: what was
/// found, or the refusal when the bytes end early or the clock gives up.
pub(super) fn hits(
    from: &mut (impl BufRead + Seek),
    size: u64,
    settings: bool,
    pace: &Pace<'_>,
) -> Result<Hits, &'static str> {
    let mut found = Hits::default();
    let mut line = Vec::new();
    let mut zero = false;
    let mut left = size;
    let mut number = 0;
    while left > 0 {
        line.clear();
        let read = from
            .take(left)
            .read_until(b'\n', &mut line)
            .map_err(|_| FAILED)?;
        if read == 0 {
            return Err(FAILED);
        }
        left -= read as u64;
        number += 1;
        pace.step(read)?;
        zero = zero || line.contains(&0);
        let text = String::from_utf8_lossy(line.strip_suffix(b"\n").unwrap_or(&line));
        found.look(number, &text, settings, pace)?;
    }
    if zero {
        let back = i64::try_from(size).map_err(|_| FAILED)?;
        for unit in [u16::from_le_bytes, u16::from_be_bytes] {
            for skip in [0, 1] {
                from.seek_relative(-back).map_err(|_| FAILED)?;
                let mut again = from.take(size);
                wide(&mut again, unit, skip, settings, pace, &mut found)?;
            }
        }
    }
    Ok(found)
}

/// Looks through bytes as UTF-16 of one byte order whose units start at `skip`. Zero units
/// are left out, which covers UTF-32 too.
fn wide(
    from: &mut impl BufRead,
    unit: fn([u8; 2]) -> u16,
    skip: usize,
    settings: bool,
    pace: &Pace<'_>,
    found: &mut Hits,
) -> Result<(), &'static str> {
    let mut line = String::new();
    let mut number = 1;
    let mut foreign = 0;
    let mut low = None;
    let mut skip = skip;
    loop {
        let held = from.fill_buf().map_err(|_| FAILED)?;
        let read = held.len();
        let padding: &[u8] = if read == 0 && low.is_some() {
            &[0]
        } else {
            &[]
        };
        for byte in held.iter().chain(padding).skip(skip) {
            let Some(first) = low.take() else {
                low = Some(*byte);
                continue;
            };
            match unit([first, *byte]) {
                0 | 0xfeff => {}
                0x0a => {
                    found.look(number, &line, settings, pace)?;
                    line.clear();
                    number += 1;
                    foreign = 0;
                }
                other => {
                    let c = char::from_u32(other.into()).unwrap_or(char::REPLACEMENT_CHARACTER);
                    foreign = if c.is_ascii() { 0 } else { foreign + 1 };
                    if foreign <= FOREIGN_MAX {
                        line.push(c);
                    }
                }
            }
        }
        skip = 0;
        if read == 0 {
            return found.look(number, &line, settings, pace);
        }
        from.consume(read);
        pace.step(read)?;
    }
}

/// The kind of secret a name holds, if it holds one. Input: a path or a branch.
pub(super) fn in_name(name: &str) -> Option<&'static str> {
    let pace = Pace::new(&|| None);
    kind(name, false, &pace).ok().flatten()
}

/// A path as a finding may show it: from a secret's known first letters on, the rest of that
/// part is stars. Input: the path. Output: the text.
pub(super) fn shown(path: &str) -> String {
    if in_name(path).is_none() {
        return path.to_owned();
    }
    let pace = Pace::new(&|| None);
    let parts: Vec<String> = path
        .split('/')
        .map(|part| match token(part, &pace) {
            Ok(Some(start)) => format!("{}***", &part[..start.end]),
            _ if in_name(part).is_some() => "***".to_owned(),
            _ => part.to_owned(),
        })
        .collect();
    let text = parts.join("/");
    if in_name(&text).is_some() {
        return "***".to_owned();
    }
    text
}

fn kind(line: &str, settings: bool, pace: &Pace<'_>) -> Result<Option<&'static str>, &'static str> {
    if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY-----") {
        return Ok(Some("private_key"));
    }
    if token(line, pace)?.is_some() {
        return Ok(Some("token"));
    }
    Ok((settings && named_value(line, pace)?).then_some(NAMED_VALUE))
}

fn name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

/// Where a line has a run that starts with a known token prefix and goes on as a generated
/// token does, with a digit and an uppercase letter. Output: the place of the prefix, or none.
pub(super) fn token(line: &str, pace: &Pace<'_>) -> Result<Option<Range<usize>>, &'static str> {
    let mut next = 0;
    for run in line.as_bytes().split(|byte| !name_byte(*byte)) {
        let start = next;
        next += run.len() + 1;
        if run.is_empty() {
            continue;
        }
        pace.step(run.len())?;
        let (head, after) = line.split_at(next - 1);
        if let Some(prefix) = opening(&head[start..], after) {
            return Ok(Some(start..start + prefix.len()));
        }
    }
    Ok(None)
}

/// The known prefix a run starts with when the rest of it looks generated; `eyJ` counts
/// only when what follows the run opens a second part.
fn opening(run: &str, after: &str) -> Option<&'static str> {
    PREFIXES.into_iter().find(|prefix| {
        let Some(body) = run.strip_prefix(prefix) else {
            return false;
        };
        let has = |wanted: fn(&u8) -> bool| body.as_bytes().iter().any(wanted);
        let generated =
            body.len() >= TOKEN_BODY_MIN && has(u8::is_ascii_digit) && has(u8::is_ascii_uppercase);
        generated && (*prefix != "eyJ" || after.starts_with(".eyJ"))
    })
}

/// Whether a file of this name holds settings, whose named values are looked at too.
pub(super) fn settings_file(path: &str) -> bool {
    let leaf = path.rsplit_once('/').map_or(path, |(_, leaf)| leaf);
    let name = leaf.to_ascii_lowercase();
    let ending = |extension: &&str| name.ends_with(extension);
    name.starts_with(".env.")
        || SETTINGS_EXTENSIONS.iter().any(ending)
        || SETTINGS_NAMES.contains(&name.as_str())
}

/// Whether a settings line gives a credential-named key a literal value. Every byte is
/// looked at a bounded number of times, however many keys one line has.
fn named_value(line: &str, pace: &Pace<'_>) -> Result<bool, &'static str> {
    let trimmed = line.trim_start();
    let trimmed = trimmed.strip_prefix("export ").unwrap_or(trimmed);
    if trimmed.starts_with(['#', ';', '!']) {
        return Ok(false);
    }
    let mut plain: Option<Value> = None;
    let mut before = 0;
    for (at, separator) in trimmed.match_indices(['=', ':']) {
        pace.step(at - before)?;
        before = at;
        let key = trimmed[..at].trim_end().trim_end_matches(['"', '\'']);
        let start = key
            .bytes()
            .rposition(|byte| !name_byte(byte))
            .map_or(0, |at| at + 1);
        let name = key[start..].to_ascii_lowercase().replace('-', "_");
        let credential = KEY_NAMES.contains(&name.as_str())
            || KEY_ENDS.iter().any(|ending| name.ends_with(ending));
        if !credential {
            continue;
        }
        let rest = trimmed[at + separator.len()..].trim_start();
        let start = trimmed.len() - rest.len();
        let literal = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let start = start + 1;
                let length = trimmed[start..].find(quote);
                let end = length.map_or(trimmed.len(), |length| start + length);
                pace.step(end - start)?;
                Value::of(trimmed, start, end).literal(trimmed, start)
            }
            _ => {
                if plain.as_ref().is_none_or(|value| start >= value.end) {
                    let length = rest.find(|c: char| c.is_whitespace() || c == ',' || c == ';');
                    let end = length.map_or(trimmed.len(), |length| start + length);
                    pace.step(end - start)?;
                    plain = Some(Value::of(trimmed, start, end));
                }
                plain
                    .as_ref()
                    .is_some_and(|value| value.literal(trimmed, start))
            }
        };
        if literal {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Where a value ends and, for each kind of byte and for a placeholder's word, the place just
/// after its last start, so any later start in the same value is judged without another look.
struct Value {
    end: usize,
    digit: usize,
    upper: usize,
    lower: usize,
    symbol: usize,
    filled: usize,
    word: usize,
}

impl Value {
    fn of(line: &str, start: usize, end: usize) -> Self {
        let bytes = &line.as_bytes()[start..end];
        let last = |wanted: fn(u8) -> bool| {
            bytes
                .iter()
                .rposition(|byte| wanted(*byte))
                .map_or(0, |at| start + at + 1)
        };
        let lower = line[start..end].to_ascii_lowercase();
        Self {
            end,
            digit: last(|byte| byte.is_ascii_digit()),
            upper: last(|byte| byte.is_ascii_uppercase()),
            lower: last(|byte| byte.is_ascii_lowercase()),
            symbol: last(|byte| {
                !byte.is_ascii_alphanumeric() && !matches!(byte, b'_' | b'-' | b'.' | b'/')
            }),
            filled: last(|byte| !matches!(byte, b'x' | b'X' | b'*' | b'.' | b'-' | b'_' | b'0')),
            word: PLACEHOLDER_WORDS
                .iter()
                .filter_map(|word| lower.rfind(word))
                .max()
                .map_or(0, |at| start + at + 1),
        }
    }

    /// Whether the value from `start` on is a literal secret: long enough, no placeholder or
    /// reference, and not a plain lowercase word, name or path.
    fn literal(&self, line: &str, start: usize) -> bool {
        assert!(start <= self.end);
        let value = &line[start..self.end];
        let placeholder = value.starts_with(['$', '%', '<', '{', '[', '!', '*'])
            || PLACEHOLDER_STARTS.iter().any(|word| {
                value
                    .get(..word.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(word))
            })
            || PLACEHOLDERS
                .iter()
                .any(|word| value.eq_ignore_ascii_case(word))
            || self.word > start
            || self.filled <= start;
        value.len() >= NAMED_VALUE_MIN
            && !placeholder
            && (self.digit > start
                || self.symbol > start
                || (self.upper > start && self.lower > start))
    }
}

#[cfg(test)]
mod tests;
