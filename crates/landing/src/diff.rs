use crate::{LISTING_BYTES_MAX, PATH_BYTES_MAX};
use std::ops::Range;

/// The most bytes of a patch read; past it the patch reads as cut.
pub const DIFF_BYTES_MAX: usize = 4 * 1024 * 1024;
/// The most bytes of line text one page holds.
pub const PAGE_BUDGET: usize = 24 * 1024;
/// The most bytes of one line's text; a longer line reads clipped to it.
pub const LINE_BYTES_MAX: usize = PAGE_BUDGET;
/// The most lines one page holds.
pub const PAGE_LINES_MAX: usize = 512;
/// The most files a raw list, a numstat list or a patch holds.
pub const FILES_MAX: usize = 65_536;
/// The most hunks one patch holds.
pub const HUNKS_MAX: usize = 65_536;

/// A `--raw -z` output that is not well formed.
pub const RAW_INVALID: &str = "diff_raw_invalid";
/// A `--numstat -z` output that is not well formed.
pub const NUMSTAT_INVALID: &str = "diff_numstat_invalid";
/// A patch that is not well formed where it was read whole.
pub const PATCH_INVALID: &str = "diff_patch_invalid";
/// A raw or numstat list over its byte or record bound.
pub const TOO_LARGE: &str = "diff_too_large";

/// How a raw record says a path changed; a rename or copy carries its similarity score.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Added,
    Copied(u8),
    Deleted,
    Modified,
    Renamed(u8),
    TypeChanged,
    Unmerged,
    Unknown,
}

/// One `--raw -z` record: its modes and object ids, how it changed, its path and, for a
/// rename or copy, the path it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawChange<'a> {
    pub status: Status,
    pub path: &'a [u8],
    pub old_path: Option<&'a [u8]>,
    pub old_mode: u32,
    pub new_mode: u32,
    pub old_oid: &'a str,
    pub new_oid: &'a str,
}

/// One `--numstat -z` record: the lines added and removed, none for a binary file, its
/// path and, for a rename, the path it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineCount<'a> {
    pub added: Option<u32>,
    pub removed: Option<u32>,
    pub path: &'a [u8],
    pub old_path: Option<&'a [u8]>,
}

/// How a patch's file changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
}

/// What one body line of a hunk is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Add,
    Remove,
    NoNewline,
}

/// One body line: its kind and its text after the mark, clipped at [`LINE_BYTES_MAX`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line<'a> {
    pub kind: LineKind,
    pub text: &'a [u8],
    pub clipped: bool,
}

/// One hunk: its old and new start and count, and its body lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk<'a> {
    pub old: (u32, u32),
    pub new: (u32, u32),
    pub lines: Vec<Line<'a>>,
}

/// One file of a patch: its paths unquoted, how it changed, its modes, similarity, whether
/// it is binary, and its hunks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff<'a> {
    pub old_path: Option<Vec<u8>>,
    pub new_path: Option<Vec<u8>>,
    pub status: FileStatus,
    pub old_mode: Option<u32>,
    pub new_mode: Option<u32>,
    pub similarity: Option<u8>,
    pub binary: bool,
    pub hunks: Vec<Hunk<'a>>,
}

/// A patch read: its files, and whether it was cut or stopped at a bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patch<'a> {
    pub files: Vec<FileDiff<'a>>,
    pub overflow: bool,
}

/// One cut of a hunk too large for one page: the hunk, this part's number from one, how
/// many parts there are, and the lines it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub hunk: u32,
    pub number: u32,
    pub of: u32,
    pub lines: Range<u32>,
}

/// One page: its index, the next page, the file it shows, whether the file's header rides
/// on it, the whole hunks it holds, or the one part of a hunk it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub index: u32,
    pub next: Option<u32>,
    pub file: u32,
    pub header: bool,
    pub hunks: Range<u32>,
    pub part: Option<Part>,
}

/// Reads a `diff-tree -r -z --raw --no-abbrev` output, skipping blank fields between
/// records. Input: the output. Output: the records, or [`RAW_INVALID`] or [`TOO_LARGE`].
pub fn raw(bytes: &[u8]) -> Result<Vec<RawChange<'_>>, &'static str> {
    if bytes.len() > LISTING_BYTES_MAX {
        return Err(TOO_LARGE);
    }
    let mut fields = bytes.split(|byte| *byte == 0);
    let mut changes = Vec::new();
    while let Some(field) = fields.next() {
        if field.is_empty() {
            continue;
        }
        if changes.len() == FILES_MAX {
            return Err(TOO_LARGE);
        }
        let record = field.strip_prefix(b":").ok_or(RAW_INVALID)?;
        let record = std::str::from_utf8(record).map_err(|_| RAW_INVALID)?;
        let parts: Vec<&str> = record.split(' ').collect();
        let [old_mode, new_mode, old_oid, new_oid, status] = parts[..] else {
            return Err(RAW_INVALID);
        };
        let status = raw_status(status).ok_or(RAW_INVALID)?;
        let mut path = || {
            fields
                .next()
                .filter(|path| !path.is_empty())
                .ok_or(RAW_INVALID)
        };
        let first = path()?;
        let (path, old_path) = match status {
            Status::Renamed(_) | Status::Copied(_) => (path()?, Some(first)),
            _ => (first, None),
        };
        changes.push(RawChange {
            status,
            path,
            old_path,
            old_mode: mode(old_mode).ok_or(RAW_INVALID)?,
            new_mode: mode(new_mode).ok_or(RAW_INVALID)?,
            old_oid: object(old_oid).ok_or(RAW_INVALID)?,
            new_oid: object(new_oid).ok_or(RAW_INVALID)?,
        });
    }
    assert!(changes.len() <= FILES_MAX);
    Ok(changes)
}

/// The status of a raw record: one letter, with a score from 0 to 100 that a rename and a
/// copy must carry. Input: the field. Output: the status, or none.
fn raw_status(field: &str) -> Option<Status> {
    let (letter, score) = field.split_at_checked(1)?;
    let score = if score.is_empty() {
        None
    } else {
        Some(digits(score).filter(|score| *score <= 100)? as u8)
    };
    Some(match (letter, score) {
        ("A", None) => Status::Added,
        ("D", None) => Status::Deleted,
        ("M", _) => Status::Modified,
        ("T", None) => Status::TypeChanged,
        ("U", None) => Status::Unmerged,
        ("X", None) => Status::Unknown,
        ("R", Some(score)) => Status::Renamed(score),
        ("C", Some(score)) => Status::Copied(score),
        _ => return None,
    })
}

/// A file mode: six octal digits. Input: the text. Output: the mode, or none.
fn mode(text: &str) -> Option<u32> {
    (text.len() == 6 && text.bytes().all(|byte| matches!(byte, b'0'..=b'7')))
        .then(|| u32::from_str_radix(text, 8).ok())
        .flatten()
}

/// A full object id: 40 or 64 lower-case hex. Input: the text. Output: the id, or none.
fn object(text: &str) -> Option<&str> {
    (matches!(text.len(), 40 | 64)
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
    .then_some(text)
}

/// A count of plain decimal digits that fits a u32. Input: the text. Output: the count,
/// or none.
fn digits(text: &str) -> Option<u32> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// Reads a `diff-tree -r -z -M --numstat` output: added and removed counts, `-` for a
/// binary file, and a path, or an empty path field followed by a rename's two paths.
/// Input: the output. Output: the records, or [`NUMSTAT_INVALID`] or [`TOO_LARGE`].
pub fn numstat(bytes: &[u8]) -> Result<Vec<LineCount<'_>>, &'static str> {
    if bytes.len() > LISTING_BYTES_MAX {
        return Err(TOO_LARGE);
    }
    let mut fields = bytes.split(|byte| *byte == 0);
    let mut counts = Vec::new();
    while let Some(field) = fields.next() {
        if field.is_empty() {
            continue;
        }
        if counts.len() == FILES_MAX {
            return Err(TOO_LARGE);
        }
        let mut parts = field.splitn(3, |byte| *byte == b'\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err(NUMSTAT_INVALID);
        };
        let count = |text: &[u8]| match text {
            b"-" => Ok(None),
            _ => std::str::from_utf8(text)
                .ok()
                .and_then(digits)
                .map(Some)
                .ok_or(NUMSTAT_INVALID),
        };
        let (added, removed) = (count(added)?, count(removed)?);
        let mut next = || {
            fields
                .next()
                .filter(|path| !path.is_empty())
                .ok_or(NUMSTAT_INVALID)
        };
        let (path, old_path) = if path.is_empty() {
            let old = next()?;
            (next()?, Some(old))
        } else {
            (path, None)
        };
        counts.push(LineCount {
            added,
            removed,
            path,
            old_path,
        });
    }
    assert!(counts.len() <= FILES_MAX);
    Ok(counts)
}

/// A `---` or `+++` path: none until its line is read, then the path, or none for
/// `/dev/null`.
type Marked = Option<Option<Vec<u8>>>;

/// The paths a file's header named, before its status decides which side exists.
#[derive(Default)]
struct Named {
    git: Option<(Vec<u8>, Vec<u8>)>,
    moved: (Option<Vec<u8>>, Option<Vec<u8>>),
    marked: (Marked, Marked),
}

/// A file being read: its fields so far and the paths its header named.
struct Reading<'a> {
    file: FileDiff<'a>,
    named: Named,
}

/// Reads a `diff-tree -r -p -M --no-ext-diff --no-textconv --no-color` output into files
/// and hunks, each hunk body read by its counts. `cut` says the read stopped at its bound;
/// input over [`DIFF_BYTES_MAX`] reads as cut and only the bound is read. A cut patch keeps
/// every whole file and the complete hunks of the last one, and drops a last file with no
/// complete hunk. Inputs: the output and whether it was cut. Output: the patch, or
/// [`PATCH_INVALID`] for a patch read whole that is not well formed.
pub fn patch(bytes: &[u8], cut: bool) -> Result<Patch<'_>, &'static str> {
    let cut = cut || bytes.len() > DIFF_BYTES_MAX;
    let mut input = &bytes[..bytes.len().min(DIFF_BYTES_MAX)];
    if cut {
        let end = input
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(0, |at| at + 1);
        input = &input[..end];
    } else if input.last().is_some_and(|byte| *byte != b'\n') {
        return Err(PATCH_INVALID);
    }
    let mut lines = input.split_inclusive(|byte| *byte == b'\n').peekable();
    let mut files = Vec::new();
    let mut reading: Option<Reading<'_>> = None;
    let mut hunks = 0;
    let mut stopped = false;
    while let Some(raw_line) = lines.next() {
        let line = &raw_line[..raw_line.len() - 1];
        if let Some(rest) = line.strip_prefix(b"diff --git ") {
            if let Some(done) = reading.take() {
                files.push(finished(done)?);
            }
            if files.len() == FILES_MAX {
                stopped = true;
                break;
            }
            reading = Some(Reading {
                file: FileDiff {
                    old_path: None,
                    new_path: None,
                    status: FileStatus::Modified,
                    old_mode: None,
                    new_mode: None,
                    similarity: None,
                    binary: false,
                    hunks: Vec::new(),
                },
                named: Named {
                    git: git_paths(rest),
                    ..Named::default()
                },
            });
            continue;
        }
        let current = reading.as_mut().ok_or(PATCH_INVALID)?;
        if line.starts_with(b"@@ ") {
            if current.file.binary {
                return Err(PATCH_INVALID);
            }
            if hunks == HUNKS_MAX {
                stopped = true;
                break;
            }
            match hunk(line, &mut lines)? {
                Some(read) => {
                    current.file.hunks.push(read);
                    hunks += 1;
                }
                None if cut => break,
                None => return Err(PATCH_INVALID),
            }
            continue;
        }
        if !current.file.hunks.is_empty() {
            return Err(PATCH_INVALID);
        }
        header(line, current)?;
    }
    if let Some(last) = reading {
        let partial = cut || stopped;
        if !partial || !last.file.hunks.is_empty() {
            files.push(finished(last)?);
        }
    }
    assert!(files.len() <= FILES_MAX);
    Ok(Patch {
        files,
        overflow: cut || stopped,
    })
}

/// Reads one hunk: its range line, then body lines while its counts last, then a `\\` line
/// that may follow the last one. Inputs: the range line and the lines after it. Output: the
/// hunk, none when the input ended inside it, or [`PATCH_INVALID`].
fn hunk<'a>(
    range: &[u8],
    lines: &mut std::iter::Peekable<impl Iterator<Item = &'a [u8]>>,
) -> Result<Option<Hunk<'a>>, &'static str> {
    let (old, new) = ranges(range).ok_or(PATCH_INVALID)?;
    let mut left = (old.1, new.1);
    let mut body = Vec::new();
    while left.0 > 0 || left.1 > 0 {
        let Some(raw_line) = lines.next() else {
            return Ok(None);
        };
        body.push(body_line(raw_line, &mut left, !body.is_empty())?);
    }
    if let Some(raw_line) = lines.next_if(|next| next.starts_with(b"\\")) {
        body.push(body_line(raw_line, &mut left, !body.is_empty())?);
    }
    assert_eq!(left, (0, 0));
    Ok(Some(Hunk {
        old,
        new,
        lines: body,
    }))
}

/// Reads one body line by its mark against the counts left: a context line takes one of
/// each, a removed line an old one, an added line a new one, and a `\\` line none and only
/// after another line. Inputs: the line with its newline, the old and new counts left and
/// whether a line came before. Output: the line, clipped at [`LINE_BYTES_MAX`], or
/// [`PATCH_INVALID`].
fn body_line<'a>(
    raw_line: &'a [u8],
    left: &mut (u32, u32),
    after_line: bool,
) -> Result<Line<'a>, &'static str> {
    let line = &raw_line[..raw_line.len() - 1];
    let (mark, text) = line.split_first().ok_or(PATCH_INVALID)?;
    let kind = match mark {
        b' ' if left.0 > 0 && left.1 > 0 => {
            left.0 -= 1;
            left.1 -= 1;
            LineKind::Context
        }
        b'-' if left.0 > 0 => {
            left.0 -= 1;
            LineKind::Remove
        }
        b'+' if left.1 > 0 => {
            left.1 -= 1;
            LineKind::Add
        }
        b'\\' if after_line => LineKind::NoNewline,
        _ => return Err(PATCH_INVALID),
    };
    Ok(Line {
        kind,
        text: &text[..text.len().min(LINE_BYTES_MAX)],
        clipped: text.len() > LINE_BYTES_MAX,
    })
}

/// Reads `@@ -a[,b] +c[,d] @@` and any text after it; a missing count is one. Input: the
/// line. Output: the old and new start and count, or none.
fn ranges(line: &[u8]) -> Option<((u32, u32), (u32, u32))> {
    let text = std::str::from_utf8(line).ok()?;
    let rest = text.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let (new, rest) = rest.split_once(" @@")?;
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    let span = |text: &str| match text.split_once(',') {
        Some((start, count)) => Some((digits(start)?, digits(count)?)),
        None => Some((digits(text)?, 1)),
    };
    Some((span(old)?, span(new)?))
}

/// Reads one header line of a file into its fields. Inputs: the line and the file being
/// read. Output: nothing, or [`PATCH_INVALID`] for a line no file header holds.
fn header(line: &[u8], reading: &mut Reading<'_>) -> Result<(), &'static str> {
    let file = &mut reading.file;
    let named = &mut reading.named;
    let text = utf8;
    let octal = |rest: &[u8]| mode(text(rest)?).ok_or(PATCH_INVALID);
    if let Some(rest) = line.strip_prefix(b"old mode ") {
        file.old_mode = Some(octal(rest)?);
    } else if let Some(rest) = line.strip_prefix(b"new mode ") {
        file.new_mode = Some(octal(rest)?);
    } else if let Some(rest) = line.strip_prefix(b"deleted file mode ") {
        file.old_mode = Some(octal(rest)?);
        file.status = FileStatus::Deleted;
    } else if let Some(rest) = line.strip_prefix(b"new file mode ") {
        file.new_mode = Some(octal(rest)?);
        file.status = FileStatus::Added;
    } else if let Some(rest) = line.strip_prefix(b"similarity index ") {
        let score = text(rest)?.strip_suffix('%').and_then(digits);
        file.similarity = Some(score.filter(|score| *score <= 100).ok_or(PATCH_INVALID)? as u8);
    } else if line.starts_with(b"dissimilarity index ") {
    } else if let Some(rest) = line.strip_prefix(b"rename from ") {
        file.status = FileStatus::Renamed;
        named.moved.0 = Some(unquoted(rest)?);
    } else if let Some(rest) = line.strip_prefix(b"rename to ") {
        named.moved.1 = Some(unquoted(rest)?);
    } else if let Some(rest) = line.strip_prefix(b"copy from ") {
        file.status = FileStatus::Copied;
        named.moved.0 = Some(unquoted(rest)?);
    } else if let Some(rest) = line.strip_prefix(b"copy to ") {
        named.moved.1 = Some(unquoted(rest)?);
    } else if let Some(rest) = line.strip_prefix(b"index ") {
        if let Some((_, shown)) = text(rest)?.split_once(' ') {
            let shown = mode(shown).ok_or(PATCH_INVALID)?;
            file.old_mode.get_or_insert(shown);
            file.new_mode.get_or_insert(shown);
        }
    } else if let Some(rest) = line.strip_prefix(b"--- ") {
        named.marked.0 = Some(marked(rest, b"a/")?);
    } else if let Some(rest) = line.strip_prefix(b"+++ ") {
        named.marked.1 = Some(marked(rest, b"b/")?);
    } else if line.starts_with(b"Binary files ") && line.ends_with(b" differ") {
        file.binary = true;
    } else {
        return Err(PATCH_INVALID);
    }
    Ok(())
}

/// Header text as UTF-8. Input: the bytes. Output: the text, or [`PATCH_INVALID`].
fn utf8(rest: &[u8]) -> Result<&str, &'static str> {
    std::str::from_utf8(rest).map_err(|_| PATCH_INVALID)
}

/// A `---` or `+++` path: `/dev/null` as none, else the path unquoted with its side's
/// prefix taken off. Inputs: the text and the prefix. Output: the path, or
/// [`PATCH_INVALID`].
fn marked(text: &[u8], side: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    let text = text.strip_suffix(b"	").unwrap_or(text);
    if text == b"/dev/null" {
        return Ok(None);
    }
    let path = unquoted(text)?;
    path.strip_prefix(side)
        .map(|rest| Some(rest.to_vec()))
        .ok_or(PATCH_INVALID)
}

/// The two paths of a `diff --git` line with their `a/` and `b/` taken off: two quoted
/// names, or two equal unquoted halves. Input: the text after `diff --git `. Output: the
/// paths, or none when the line does not show them plainly.
fn git_paths(text: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let (old, new) = if text.first() == Some(&b'"') {
        let (old, used) = quoted(text)?;
        let rest = text.get(used..)?.strip_prefix(b" ")?;
        let new = if rest.first() == Some(&b'"') {
            let (new, used) = quoted(rest)?;
            (used == rest.len()).then_some(new)?
        } else {
            rest.to_vec()
        };
        (old, new)
    } else {
        if text.len().is_multiple_of(2) {
            return None;
        }
        let half = text.len() / 2;
        (text[half] == b' ').then_some(())?;
        (text[..half].to_vec(), text[half + 1..].to_vec())
    };
    let old = old.strip_prefix(b"a/")?.to_vec();
    let new = new.strip_prefix(b"b/")?.to_vec();
    let quoted_pair = text.first() == Some(&b'"');
    (quoted_pair || old == new).then_some((old, new))
}

/// A path as git printed it, unquoted when git quoted it. Input: the text. Output: the
/// path, or [`PATCH_INVALID`] for a bad quote or escape.
fn unquoted(text: &[u8]) -> Result<Vec<u8>, &'static str> {
    if text.first() != Some(&b'"') {
        return Ok(text.to_vec());
    }
    match quoted(text) {
        Some((path, used)) if used == text.len() => Ok(path),
        _ => Err(PATCH_INVALID),
    }
}

/// Reads one C-quoted name from the start of a text: `\a \b \t \n \v \f \r \" \\` and three
/// octal digits. Input: the text, starting at its quote. Output: the name and the bytes the
/// quoted form used, or none for a bad escape or a missing end quote.
fn quoted(text: &[u8]) -> Option<(Vec<u8>, usize)> {
    let mut name = Vec::new();
    let mut at = 1;
    while let Some(&byte) = text.get(at) {
        match byte {
            b'"' => return Some((name, at + 1)),
            b'\\' => {
                let escaped = *text.get(at + 1)?;
                let plain = match escaped {
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b't' => b'\t',
                    b'n' => b'\n',
                    b'v' => 0x0b,
                    b'f' => 0x0c,
                    b'r' => b'\r',
                    b'"' => b'"',
                    b'\\' => b'\\',
                    b'0'..=b'3' => {
                        let octal = text.get(at + 1..at + 4)?;
                        if !octal.iter().all(|digit| matches!(digit, b'0'..=b'7')) {
                            return None;
                        }
                        let value = octal
                            .iter()
                            .fold(0u32, |value, digit| value * 8 + u32::from(digit - b'0'));
                        at += 2;
                        u8::try_from(value).ok()?
                    }
                    _ => return None,
                };
                name.push(plain);
                at += 2;
            }
            _ => {
                name.push(byte);
                at += 1;
            }
        }
    }
    None
}

/// A file read whole: its paths taken from a rename or copy first, then `---` and `+++`,
/// then the `diff --git` line, with the side that does not exist dropped. Input: the file
/// being read. Output: the file, or [`PATCH_INVALID`] when no source names its paths.
fn finished(reading: Reading<'_>) -> Result<FileDiff<'_>, &'static str> {
    let Reading { mut file, named } = reading;
    let (git_old, git_new) = named
        .git
        .map_or((None, None), |(old, new)| (Some(old), Some(new)));
    let old = named
        .moved
        .0
        .map(Some)
        .or(named.marked.0)
        .or(git_old.map(Some))
        .ok_or(PATCH_INVALID)?;
    let new = named
        .moved
        .1
        .map(Some)
        .or(named.marked.1)
        .or(git_new.map(Some))
        .ok_or(PATCH_INVALID)?;
    let (old, new) = match file.status {
        FileStatus::Added => (None, new),
        FileStatus::Deleted => (old, None),
        _ => (old, new),
    };
    let fits = |path: &Option<Vec<u8>>| {
        path.as_ref()
            .is_none_or(|path| !path.is_empty() && path.len() <= PATH_BYTES_MAX)
    };
    if (old.is_none() && new.is_none()) || !fits(&old) || !fits(&new) {
        return Err(PATCH_INVALID);
    }
    file.old_path = old;
    file.new_path = new;
    Ok(file)
}

/// The bytes and lines of a hunk's body. Input: the hunk. Output: the pair.
fn size(hunk: &Hunk<'_>) -> (usize, usize) {
    let bytes = hunk.lines.iter().map(|line| line.text.len()).sum();
    (bytes, hunk.lines.len())
}

/// Cuts a patch into pages: one file per page, whole hunks while the next fits both
/// [`PAGE_BUDGET`] and [`PAGE_LINES_MAX`], a hunk over either cut between lines into
/// numbered parts, and one empty page for a file with no hunks. The same patch always
/// gives the same pages. Input: the patch. Output: the pages, each `next` the one after.
pub fn pages(patch: &Patch<'_>) -> Vec<Page> {
    let mut pages = Vec::new();
    let mut page = |file: usize, header: bool, hunks: Range<usize>, part: Option<Part>| {
        pages.push(Page {
            index: 0,
            next: None,
            file: u32::try_from(file).expect("files are bounded"),
            header,
            hunks: index(hunks.start)..index(hunks.end),
            part,
        });
    };
    for (at, file) in patch.files.iter().enumerate() {
        let mut first = true;
        if file.hunks.is_empty() {
            page(at, true, 0..0, None);
        }
        let mut next = 0;
        while next < file.hunks.len() {
            let (bytes, lines) = size(&file.hunks[next]);
            if bytes > PAGE_BUDGET || lines > PAGE_LINES_MAX {
                let parts = parts(&file.hunks[next]);
                let of = index(parts.len());
                for (number, lines) in parts.into_iter().enumerate() {
                    let part = Part {
                        hunk: index(next),
                        number: index(number + 1),
                        of,
                        lines: index(lines.start)..index(lines.end),
                    };
                    page(at, first, next..next, Some(part));
                    first = false;
                }
                next += 1;
                continue;
            }
            let start = next;
            let (mut held_bytes, mut held_lines) = (0, 0);
            while let Some(hunk) = file.hunks.get(next) {
                let (bytes, lines) = size(hunk);
                if held_bytes + bytes > PAGE_BUDGET || held_lines + lines > PAGE_LINES_MAX {
                    break;
                }
                held_bytes += bytes;
                held_lines += lines;
                next += 1;
            }
            assert!(next > start);
            page(at, first, start..next, None);
            first = false;
        }
    }
    let count = pages.len();
    for (at, built) in pages.iter_mut().enumerate() {
        built.index = index(at);
        built.next = (at + 1 < count).then(|| index(at + 1));
    }
    for built in &pages {
        let shown = page_lines(patch, built);
        assert!(shown.len() <= PAGE_LINES_MAX);
        assert!(shown.iter().map(|line| line.text.len()).sum::<usize>() <= PAGE_BUDGET);
    }
    pages
}

/// Cuts a hunk's lines into runs that each fit both page bounds; every line fits alone,
/// since a line is clipped at the budget. Input: the hunk. Output: the line ranges, in
/// order.
fn parts(hunk: &Hunk<'_>) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut start = 0;
    let mut bytes = 0;
    for (at, line) in hunk.lines.iter().enumerate() {
        assert!(line.text.len() <= PAGE_BUDGET);
        if at - start == PAGE_LINES_MAX || bytes + line.text.len() > PAGE_BUDGET {
            runs.push(start..at);
            start = at;
            bytes = 0;
        }
        bytes += line.text.len();
    }
    runs.push(start..hunk.lines.len());
    assert!(runs.iter().all(|run| run.end > run.start));
    runs
}

/// An index that fits a page field, which the file, hunk and line bounds keep true.
/// Input: the index. Output: it as a u32.
fn index(at: usize) -> u32 {
    u32::try_from(at).expect("bounded by the patch bound")
}

/// The body lines one page shows, in order. Inputs: the patch and the page. Output: the
/// lines.
pub fn page_lines<'a>(patch: &Patch<'a>, page: &Page) -> Vec<Line<'a>> {
    let file = &patch.files[page.file as usize];
    match &page.part {
        Some(part) => {
            let hunk = &file.hunks[part.hunk as usize];
            hunk.lines[part.lines.start as usize..part.lines.end as usize].to_vec()
        }
        None => file.hunks[page.hunks.start as usize..page.hunks.end as usize]
            .iter()
            .flat_map(|hunk| hunk.lines.iter().copied())
            .collect(),
    }
}

#[cfg(test)]
mod tests;
