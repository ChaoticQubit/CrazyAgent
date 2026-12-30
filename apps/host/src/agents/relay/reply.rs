use super::request::{HEADERS_MAX, Lines, header_name};
use std::io::{BufRead, Read, Write};

const RESPONSE_BYTES_MAX: u64 = 512 << 20;
const RESPONSE_DROPPED: [&str; 6] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "transfer-encoding",
    "trailer",
    "upgrade",
];

/// Answers a harness with a refusal of the relay's own. Inputs: its connection and status.
pub(super) fn refuse(stream: &mut impl Write, status: u16) -> std::io::Result<()> {
    say(stream, status, &format!("agents_key_relay_{status}"))
}

/// Answers a harness with a status and words of the relay's own, which hold no character
/// JSON escapes.
pub(super) fn say(stream: &mut impl Write, status: u16, words: &str) -> std::io::Result<()> {
    assert!(!words.contains(['"', '\\']) && !words.contains(char::is_control));
    let body = format!("{{\"error\":\"{words}\"}}");
    let length = body.len();
    let reply = [
        &format!("HTTP/1.1 {status} Relay"),
        "Content-Type: application/json",
        &format!("Content-Length: {length}"),
        "Connection: close",
        "",
        &body,
    ]
    .join("\r\n");
    stream.write_all(reply.as_bytes())
}

fn status_of(line: &str) -> Option<u16> {
    let mut words = line.strip_prefix("HTTP/")?.split(' ');
    let status: u16 = words.nth(1)?.parse().ok()?;
    (100..600).contains(&status).then_some(status)
}

/// The head curl was answered with, interim answers skipped. All lines read share one
/// 64 KiB budget. Output: the status and the header lines, or 502 for anything that is not
/// an HTTP answer.
pub(super) fn answered(output: &mut impl BufRead) -> Result<(u16, Vec<String>), u16> {
    let mut lines = Lines::of(output);
    let mut next = move || lines.line().map_err(|_| 502_u16);
    loop {
        let status = status_of(&next()?).ok_or(502_u16)?;
        let mut headers = Vec::new();
        loop {
            let line = next()?;
            if line.is_empty() {
                break;
            }
            let (name, _) = line.split_once(':').ok_or(502_u16)?;
            if header_name(name) {
                headers.push(line);
            }
        }
        if status >= 200 {
            return Ok((status, headers));
        }
    }
}

/// Writes the head a harness is sent. Inputs: the status and the header lines, of which the
/// first 100 are kept.
pub(super) fn written_head(status: u16, headers: impl Iterator<Item = String>) -> String {
    let mut head = format!("HTTP/1.1 {status} Relay\r\n");
    for line in headers.take(HEADERS_MAX) {
        head += &line;
        head += "\r\n";
    }
    head + "Connection: close\r\n\r\n"
}

/// The head the harness is sent for curl's, without the headers of one connection.
/// Output: the head, or 502 for anything that is not an HTTP answer.
fn head(output: &mut impl BufRead) -> Result<String, u16> {
    let (status, headers) = answered(output)?;
    let kept = headers.into_iter().filter(|line| {
        let name = line.split(':').next().unwrap_or_default();
        !RESPONSE_DROPPED
            .iter()
            .any(|dropped| name.eq_ignore_ascii_case(dropped))
    });
    Ok(written_head(status, kept))
}

/// Streams curl's answer to the harness as it arrives, at most 512 MiB of body. A harness
/// that stops reading or a provider stream that breaks just ends it.
/// Output: Ok, or 502 when curl gave no answer.
pub(super) fn relay_reply(output: &mut impl BufRead, stream: &mut impl Write) -> Result<(), u16> {
    let head = head(output)?;
    if stream.write_all(head.as_bytes()).is_ok() {
        stream_body(&mut output.take(RESPONSE_BYTES_MAX), stream);
    }
    Ok(())
}

fn stream_body(body: &mut impl Read, stream: &mut impl Write) {
    let mut chunk = [0_u8; 16 * 1024];
    while let Ok(count @ 1..) = body.read(&mut chunk) {
        let delivered = stream
            .write_all(&chunk[..count])
            .and_then(|()| stream.flush());
        if delivered.is_err() {
            break;
        }
    }
}
