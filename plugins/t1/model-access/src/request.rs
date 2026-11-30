use alloc::string::String;
use alloc::vec::Vec;

/// The one wire code for a refused model request path. Every `PathRefused`
/// variant reports it from `code`, so callers see one stable refusal.
/// The variant names the rule for local reasons only.
pub const PATH_REFUSED: &str = "model_request_path_refused";

/// The longest request path in bytes that `check_path` accepts. Bounds every
/// later scan, the double decode among them, before any of them runs.
/// A longer path is refused as `PathRefused::TooLong`.
pub const PATH_MAX_BYTES: usize = 2048;

/// Why a model request path was refused. Each variant names the first rule the
/// path breaks, in the order `check_path` applies them. All variants share the
/// one wire code `PATH_REFUSED`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathRefused {
    Empty,
    TooLong,
    LeadingSlash,
    Scheme,
    Authority,
    DotSegment,
    Backslash,
    Control,
    EncodedControl,
    EncodedDotOrSlash,
    DoubleEncoded,
    QueryOrFragment,
}

impl PathRefused {
    /// The wire code a refusal carries. Input: the variant. Output: always
    /// `PATH_REFUSED`; the variant stays local to the plugin.
    /// One code keeps the refusal stable when rules are added.
    pub fn code(self) -> &'static str {
        PATH_REFUSED
    }
}

/// Checks a relative request path against the rules in this order: empty, over
/// `PATH_MAX_BYTES`, control byte, backslash, `?` or `#`, leading `/`, `//`, a
/// scheme in the first segment, encoded control, encoded dot/slash/backslash,
/// double encoding, `.` or `..` segment.
/// Input: the path. Output: `Ok` or the first rule it breaks.
pub fn check_path(path: &str) -> Result<(), PathRefused> {
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return Err(PathRefused::Empty);
    }
    if bytes.len() > PATH_MAX_BYTES {
        return Err(PathRefused::TooLong);
    }
    if bytes.iter().any(u8::is_ascii_control) {
        return Err(PathRefused::Control);
    }
    if bytes.contains(&b'\\') {
        return Err(PathRefused::Backslash);
    }
    if bytes.iter().any(|&b| b == b'?' || b == b'#') {
        return Err(PathRefused::QueryOrFragment);
    }
    if bytes[0] == b'/' {
        return Err(PathRefused::LeadingSlash);
    }
    if path.contains("//") {
        return Err(PathRefused::Authority);
    }
    if has_scheme(path) {
        return Err(PathRefused::Scheme);
    }
    if let Some(refused) = encoded_refusal(bytes) {
        return Err(refused);
    }
    if double_encoded(bytes) {
        return Err(PathRefused::DoubleEncoded);
    }
    if path
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Err(PathRefused::DotSegment);
    }
    Ok(())
}

/// Joins a checked path onto a base with exactly one `/` between them. Input: the
/// base and the relative path. Output: the joined text, or the path's refusal.
/// Text only: the kernel parses the result as a URL before any request.
pub fn join(base: &str, path: &str) -> Result<String, PathRefused> {
    check_path(path)?;
    let head = base.trim_end_matches('/');
    let mut out = String::with_capacity(head.len() + 1 + path.len());
    out.push_str(head);
    out.push('/');
    out.push_str(path);
    assert_eq!(out.len(), head.len() + 1 + path.len());
    assert!(out.starts_with(head));
    assert_eq!(out.as_bytes()[head.len()], b'/');
    assert_eq!(&out[head.len() + 1..], path);
    Ok(out)
}

/// True when the first segment starts with a scheme followed by `:`, as
/// `[A-Za-z][A-Za-z0-9+.-]*:`. Input: the path. Output: whether it carries a scheme.
/// A `:` in a later segment is never a scheme.
fn has_scheme(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or("");
    let Some(colon) = first.find(':') else {
        return false;
    };
    let name = &first.as_bytes()[..colon];
    match name.split_first() {
        Some((lead, rest)) => {
            lead.is_ascii_alphabetic()
                && rest
                    .iter()
                    .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'))
        }
        None => false,
    }
}

/// The value of each valid `%XX` triplet, scanned left to right without overlap.
/// Input: the text. Output: the decoded byte of every triplet, in order.
/// A `%` not followed by two hex digits is skipped as a plain byte.
fn triplets(text: &[u8]) -> Vec<u8> {
    let mut values = Vec::new();
    let mut i = 0;
    while i < text.len() {
        match triplet_at(text, i) {
            Some(value) => {
                values.push(value);
                i += 3;
            }
            None => i += 1,
        }
    }
    values
}

/// The byte a valid `%XX` at an index stands for. Input: the text and the index.
/// Output: the decoded byte, or `None` when no valid triplet starts there.
/// A triplet cut short by the end of the text is not valid.
fn triplet_at(text: &[u8], i: usize) -> Option<u8> {
    if text.get(i) != Some(&b'%') {
        return None;
    }
    let high = hex(*text.get(i + 1)?)?;
    let low = hex(*text.get(i + 2)?)?;
    Some(high * 16 + low)
}

/// The value of one hex digit in either case. Input: the byte.
/// Output: 0 to 15, or `None` for a byte that is no hex digit.
/// Accepts `0-9`, `a-f` and `A-F`.
fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// The refusal a directly encoded byte earns, control first. Input: the text.
/// Output: `EncodedControl` for `%00`-`%1f` or `%7f`, `EncodedDotOrSlash` for
/// `%2e`, `%2f` or `%5c`, else `None`.
fn encoded_refusal(text: &[u8]) -> Option<PathRefused> {
    let values = triplets(text);
    if values.iter().any(u8::is_ascii_control) {
        return Some(PathRefused::EncodedControl);
    }
    if values.iter().any(|v| matches!(v, b'.' | b'/' | b'\\')) {
        return Some(PathRefused::EncodedDotOrSlash);
    }
    None
}

/// True when decoding every valid triplet, once or more, creates a directly encoded
/// control, dot, slash or backslash. Input: the text. Output: whether it is refused.
/// Each decode shortens the text by two bytes per triplet, so the loop ends.
fn double_encoded(text: &[u8]) -> bool {
    let mut current = Vec::from(text);
    while let Some(next) = decode_once(&current) {
        assert!(next.len() < current.len());
        if encoded_refusal(&next).is_some() {
            return true;
        }
        current = next;
    }
    false
}

/// Decodes every valid triplet once. Input: the text. Output: the decoded bytes,
/// or `None` when the text holds no valid triplet.
/// Bytes outside a valid triplet are copied unchanged.
fn decode_once(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let mut decoded = false;
    let mut i = 0;
    while i < text.len() {
        match triplet_at(text, i) {
            Some(value) => {
                out.push(value);
                decoded = true;
                i += 3;
            }
            None => {
                out.push(text[i]);
                i += 1;
            }
        }
    }
    decoded.then_some(out)
}
