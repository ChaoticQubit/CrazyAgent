use super::address::{TARGET_BYTES_MAX, target_byte};
use kernel_security::relay_token::RelayToken;
use std::io::{BufRead, Read};

pub(super) const LINE_BYTES_MAX: u64 = 16 * 1024;
pub(super) const HEADER_BYTES_MAX: usize = 64 * 1024;
pub(super) const HEADERS_MAX: usize = 100;
pub(super) const BODY_BYTES_MAX: usize = 64 << 20;

/// One request the harness sent: method, origin-form target, headers in order with
/// lowercase names, and the whole body.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(super) struct Incoming {
    pub(super) method: String,
    pub(super) target: String,
    pub(super) headers: Vec<(String, String)>,
    pub(super) body: Vec<u8>,
}

/// Which header carried the placeholder, so the real key goes back in the same form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyHeader {
    XApiKey,
    Bearer,
    XGoogApiKey,
}

/// The lines of one head, which together may take 64 KiB, each at most 16 KiB.
pub(super) struct Lines<'a, R> {
    reader: &'a mut R,
    taken: usize,
}

impl<'a, R: BufRead> Lines<'a, R> {
    pub(super) fn of(reader: &'a mut R) -> Self {
        Self { reader, taken: 0 }
    }

    /// The next line without its end. Output: the text, 431 when it is unfinished or
    /// past a limit, or 400 when it cannot be read or is not UTF-8.
    pub(super) fn line(&mut self) -> Result<String, u16> {
        let mut bytes = Vec::new();
        let mut capped = Read::take(&mut *self.reader, LINE_BYTES_MAX);
        if capped.read_until(b'\n', &mut bytes).is_err() {
            return Err(400);
        }
        self.taken += bytes.len();
        if bytes.pop() != Some(b'\n') || self.taken > HEADER_BYTES_MAX {
            return Err(431);
        }
        if bytes.last() == Some(&b'\r') {
            bytes.truncate(bytes.len() - 1);
        }
        String::from_utf8(bytes).map_err(|_| 400_u16)
    }
}

/// Whether text is a header name: a non-empty HTTP token.
pub(super) fn header_name(name: &str) -> bool {
    const MARKS: &str = "!#$%&'*+-.^_`|~";
    let token = |letter: char| letter.is_ascii_alphanumeric() || MARKS.contains(letter);
    !name.is_empty() && name.chars().all(token)
}

/// The method and target of a request line. Output: them, or the status refusing the line:
/// 400 unless it is three words, then 505, 405 and 400 for the version, method and target.
fn request_line<'a>(line: &'a str, methods: &[&str]) -> Result<(&'a str, &'a str), u16> {
    let words: Vec<&str> = line.splitn(4, ' ').collect();
    let &[method, target, version] = words.as_slice() else {
        return Err(400);
    };
    if !["HTTP/1.1", "HTTP/1.0"].contains(&version) {
        return Err(505);
    }
    if !methods.contains(&method) {
        return Err(405);
    }
    let origin_form = target.starts_with('/') && target.bytes().all(target_byte);
    if !origin_form || target.len() > TARGET_BYTES_MAX {
        return Err(400);
    }
    Ok((method, target))
}

fn header_field(line: &str) -> Option<(String, String)> {
    let (name, rest) = line.split_once(':')?;
    let value = rest.trim_matches([' ', '\t']);
    let clean = header_name(name) && !value.contains(char::is_control);
    clean.then(|| (name.to_ascii_lowercase(), value.into()))
}

/// Reads the request line and headers only, so the relay can check the token before it
/// reads any body: GET or POST, an origin-form target, at most 100 headers in 64 KiB.
/// Output: the request with an empty body, or the HTTP status to refuse it with.
pub(super) fn read_head(reader: &mut impl BufRead) -> Result<Incoming, u16> {
    read_head_of(reader, &["GET", "POST"])
}

/// [`read_head`] for a relay that takes these methods.
pub(super) fn read_head_of(reader: &mut impl BufRead, methods: &[&str]) -> Result<Incoming, u16> {
    let mut lines = Lines::of(reader);
    let first = lines.line()?;
    let (method, target) = request_line(&first, methods)?;
    let mut headers = Vec::new();
    loop {
        let line = lines.line()?;
        if line.is_empty() {
            return Ok(Incoming {
                method: method.into(),
                target: target.into(),
                headers,
                body: Vec::new(),
            });
        }
        match header_field(&line) {
            Some(field) if headers.len() < HEADERS_MAX => headers.push(field),
            _ => return Err(400),
        }
    }
}

/// Reads exactly `count` more bytes of the body, unless that would pass `most`.
fn append(
    reader: &mut impl BufRead,
    body: &mut Vec<u8>,
    count: usize,
    most: usize,
) -> Result<(), u16> {
    let held = body.len();
    assert!(held <= most);
    if count > most - held {
        return Err(413);
    }
    body.resize(held + count, 0);
    reader.read_exact(&mut body[held..]).map_err(|_| 400_u16)
}

/// Reads the body the headers announce: at most 64 MiB by Content-Length or chunks, written
/// as HTTP writes them and announced once.
/// Inputs: the reader positioned after the headers and the request's headers.
/// Output: the body, or 400, 413, 431 or 501 to refuse it with.
pub(super) fn read_body(
    reader: &mut impl BufRead,
    headers: &[(String, String)],
) -> Result<Vec<u8>, u16> {
    read_body_within(reader, headers, BODY_BYTES_MAX)
}

/// [`read_body`] with `most` as the byte limit.
pub(super) fn read_body_within(
    reader: &mut impl BufRead,
    headers: &[(String, String)],
    most: usize,
) -> Result<Vec<u8>, u16> {
    let only = |wanted: &str| {
        let mut named = headers.iter().filter(|(name, _)| name == wanted);
        let first = named.next().map(|(_, value)| value.as_str());
        match named.next() {
            None => Ok(first),
            Some(_) => Err(400_u16),
        }
    };
    let mut body = Vec::new();
    match (only("transfer-encoding")?, only("content-length")?) {
        (Some(_), Some(_)) => return Err(400),
        (Some(coding), None) if coding.eq_ignore_ascii_case("chunked") => {
            while let Some(size) = chunk_size(reader)? {
                append(reader, &mut body, size, most)?;
                if !Lines::of(reader).line()?.is_empty() {
                    return Err(400);
                }
            }
        }
        (Some(_), None) => return Err(501),
        (None, Some(length)) => {
            if !length.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(400);
            }
            let count = length.parse().map_err(|_| 400_u16)?;
            append(reader, &mut body, count, most)?;
        }
        (None, None) => {}
    }
    Ok(body)
}

/// The size on the next chunk's first line, or none for the last chunk, whose trailers are
/// read past.
fn chunk_size(reader: &mut impl BufRead) -> Result<Option<usize>, u16> {
    let line = Lines::of(reader).line()?;
    let digits = line.split_once(';').map_or(line.as_str(), |(size, _)| {
        size.trim_end_matches([' ', '\t'])
    });
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(400);
    }
    let size = usize::from_str_radix(digits, 16).map_err(|_| 400_u16)?;
    if size > 0 {
        return Ok(Some(size));
    }
    let mut trailers = Lines::of(reader);
    while !trailers.line()?.is_empty() {}
    Ok(None)
}

/// Finds the placeholder the harness sent: `x-api-key: <token>`,
/// `authorization: Bearer <token>` or, as Google's SDK sends a Gemini key,
/// `x-goog-api-key: <token>`, compared in constant time and looked for in that order.
/// Output: which header carried it, or none when the token is missing or wrong.
pub(super) fn authorized(incoming: &Incoming, token: &RelayToken) -> Option<KeyHeader> {
    let forms = [
        ("x-api-key", "", KeyHeader::XApiKey),
        ("authorization", "Bearer ", KeyHeader::Bearer),
        ("x-goog-api-key", "", KeyHeader::XGoogApiKey),
    ];
    forms.into_iter().find_map(|(wanted, prefix, form)| {
        let carried = incoming.headers.iter().any(|(name, value)| {
            name == wanted
                && value
                    .strip_prefix(prefix)
                    .is_some_and(|rest| token.matches(rest))
        });
        carried.then_some(form)
    })
}
