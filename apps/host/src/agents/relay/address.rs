use kernel_security::net::{Query, target};

/// The refusal of an address no key may be sent to.
const UPSTREAM_REFUSED: &str = "agents_endpoint_refused";
/// The longest request target; a base path may take half of it.
pub(super) const TARGET_BYTES_MAX: usize = 8 * 1024;
const DECODE_ROUNDS_MAX: usize = 4;

/// Where a relay forwards: the provider origin, the base path the agent is confined to
/// (empty for the whole origin) and the only scheme curl may use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Upstream {
    pub(super) origin: String,
    pub(super) path: String,
    pub(super) scheme: &'static str,
}

/// Whether a byte may stand in a request target: visible ASCII but `"`, `\` and `#`.
pub(super) fn target_byte(byte: u8) -> bool {
    byte.is_ascii_graphic() && !b"\"\\#".contains(&byte)
}

/// Checks a provider base URL with the kernel's shared target rule (https anywhere, plain
/// http only to loopback, no user, password, query or fragment), then the base path.
/// Input: the base URL. Output: the upstream, or `agents_endpoint_refused`.
pub(super) fn upstream(base_url: &str) -> Result<Upstream, &'static str> {
    let Ok(allowed) = target(base_url, Query::Refused) else {
        return Err(UPSTREAM_REFUSED);
    };
    let url = allowed.url;
    let scheme = ["https", "http"]
        .into_iter()
        .find(|known| *known == url.scheme());
    let Some(scheme) = scheme else {
        unreachable!("the target rule allows only https and http");
    };
    let mut path = String::from(url.path());
    while path.ends_with('/') {
        path.pop();
    }
    let fits = path.len() <= TARGET_BYTES_MAX / 2 && path.bytes().all(target_byte);
    fits.then(|| Upstream {
        origin: url.origin().ascii_serialization(),
        path,
        scheme,
    })
    .ok_or(UPSTREAM_REFUSED)
}

/// Keeps the agent inside the provider base path: the target's path must be the base path
/// or below it, with no `.` or `..` segment as written or percent-decoded.
/// Output: Ok, or 404.
pub(super) fn confined(target: &str, upstream: &Upstream) -> Result<(), u16> {
    let path = target.split_once('?').map_or(target, |(path, _)| path);
    let base = upstream.path.as_str();
    match path.strip_prefix(base) {
        Some(rest) if base.is_empty() || matches!(rest.bytes().next(), None | Some(b'/')) => {
            (!dot_segment(path)).then_some(()).ok_or(404)
        }
        _ => Err(404),
    }
}

/// Whether a request path holds a `.` or `..` segment as written or after percent-decoding
/// it up to 4 times, as a provider might; `/` and `\` both end a segment, and a path that
/// still decodes further after the last round counts as one.
/// Input: the path. Output: true when the path must be refused.
fn dot_segment(path: &str) -> bool {
    let mut bytes = path.as_bytes().to_vec();
    let mut rounds = 0;
    loop {
        let mut segments = bytes.split(|byte| b"/\\".contains(byte));
        if segments.any(|segment| matches!(segment, b"." | b"..")) {
            return true;
        }
        if !decode_once(&mut bytes) {
            return false;
        }
        if rounds == DECODE_ROUNDS_MAX {
            return true;
        }
        rounds += 1;
    }
}

/// Decodes, in place, every `%` followed by two hex digits once.
/// Input: the bytes. Output: whether anything was decoded.
fn decode_once(bytes: &mut Vec<u8>) -> bool {
    let before = bytes.len();
    let Some(first) = bytes.iter().position(|byte| *byte == b'%') else {
        return false;
    };
    let digit = |byte: u8| char::from(byte).to_digit(16);
    let (mut read, mut write) = (first, first);
    while read < before {
        let escaped = match bytes[read..] {
            [b'%', high, low, ..] => digit(high)
                .zip(digit(low))
                .and_then(|(high, low)| u8::try_from(high * 16 + low).ok()),
            _ => None,
        };
        bytes[write] = escaped.unwrap_or(bytes[read]);
        read += if escaped.is_some() { 3 } else { 1 };
        write += 1;
    }
    bytes.truncate(write);
    assert!(write <= before);
    write < before
}
