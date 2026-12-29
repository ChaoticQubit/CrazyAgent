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
    let body = format!("{{\"error\":\"agents_key_relay_{status}\"}}");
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

/// The head the harness is sent for curl's: interim answers skipped, headers of one
/// connection dropped, at most 100 kept. All lines read share one 64 KiB budget.
/// Output: the head, or 502 for anything that is not an HTTP answer.
fn head(output: &mut impl BufRead) -> Result<String, u16> {
    let mut lines = Lines::of(output);
    let mut next = move || lines.line().map_err(|_| 502_u16);
    loop {
        let status = status_of(&next()?).ok_or(502_u16)?;
        let mut kept = format!("HTTP/1.1 {status} Relay\r\n");
        let mut count = 0;
        loop {
            let line = next()?;
            if line.is_empty() {
                break;
            }
            let (name, _) = line.split_once(':').ok_or(502_u16)?;
            let hop = RESPONSE_DROPPED
                .iter()
                .any(|dropped| name.eq_ignore_ascii_case(dropped));
            if count < HEADERS_MAX && header_name(name) && !hop {
                kept += &line;
                kept += "\r\n";
                count += 1;
            }
        }
        if status >= 200 {
            return Ok(kept + "Connection: close\r\n\r\n");
        }
    }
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
