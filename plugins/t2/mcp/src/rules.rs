use alloc::string::String;
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::address::{Leads, leads};

/// Names the app and Claude Code keep for their own servers.
const RESERVED: [&str; 4] = [
    "crazyagent-team",
    "workspace",
    "claude-in-chrome",
    "computer-use",
];

const NAME_BYTES_MAX: usize = 64;
const PROGRAM_BYTES_MAX: usize = 1024;
const ARGS_MAX: usize = 32;
const ARG_BYTES_MAX: usize = 1024;
const LINE_BYTES_MAX: usize = 4096;
const URL_BYTES_MAX: usize = 2048;

/// Ports of this computer that no agent is given: a sign-in's, a local model's, a debugger's,
/// Docker's and the app's own model proxies and key relays.
const KEPT_PORTS: [u16; 9] = [1455, 2345, 2375, 2376, 5005, 5678, 9222, 9229, 11434];
/// The first of the 256 ports the app's proxies and relays take.
const APP_PORTS_FROM: u16 = if cfg!(target_os = "linux") {
    29_300
} else {
    41_300
};

/// Whether no agent is given a port of this computer.
pub(crate) fn port_kept(port: u16) -> bool {
    port == 0
        || KEPT_PORTS.contains(&port)
        || (APP_PORTS_FROM..APP_PORTS_FROM + 256).contains(&port)
}

/// Key prefixes of well known services, each with the bytes a whole key has at least.
const KEYS: [(&str, usize); 15] = [
    ("sk-", 20),
    ("sk_live_", 20),
    ("rk_live_", 20),
    ("ghp_", 20),
    ("gho_", 20),
    ("ghu_", 20),
    ("ghs_", 20),
    ("ghr_", 20),
    ("github_pat_", 30),
    ("glpat-", 20),
    ("xoxb-", 20),
    ("xoxp-", 20),
    ("xapp-", 20),
    ("AIza", 30),
    ("lin_api_", 20),
];

/// Endings of a setting's name whose value is a key.
const SECRET_NAMES: [&str; 13] = [
    "apikey",
    "api_key",
    "api-key",
    "access-key",
    "access_key",
    "token",
    "secret",
    "password",
    "passwd",
    "pwd",
    "-pass",
    "_pass",
    "authorization",
];

pub(crate) fn refused(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}

/// Checks a server's name, which is also its key in each agent's settings.
pub(crate) fn name(name: &str) -> Result<(), Refusal> {
    let shaped = (1..=NAME_BYTES_MAX).contains(&name.len())
        && name
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric());
    if !shaped || RESERVED.contains(&name) {
        return Err(refused("mcp_name_invalid"));
    }
    Ok(())
}

/// The most keys one server is given.
const KEYS_PER_SERVER: usize = 16;

/// Checks one key's name, which is the variable a command is run with or the header an
/// address is sent: 1 to 64 letters, digits, `_` or `-`, starting with a letter or `_`.
fn key_name(name: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_alphabetic() || byte == b'_';
    let mut bytes = name.bytes();
    match bytes.next() {
        Some(first) if word(first) && name.len() <= NAME_BYTES_MAX => {
            bytes.all(|byte| word(byte) || byte.is_ascii_digit() || byte == b'-')
        }
        _ => false,
    }
}

/// Headers of a request that are the protocol's or the connection's own, so no key is sent
/// in them.
const OWN_HEADERS: [&str; 19] = [
    "accept",
    "accept-encoding",
    "connection",
    "content-encoding",
    "content-length",
    "content-type",
    "cookie",
    "expect",
    "host",
    "keep-alive",
    "last-event-id",
    "mcp-method",
    "mcp-name",
    "mcp-protocol-version",
    "mcp-session-id",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// A header's name as servers tell headers apart: in lowercase, `_` read as `-`.
fn header(name: &str) -> String {
    name.to_ascii_lowercase().replace('_', "-")
}

/// Checks the keys a server is added with. Inputs: the names and whether the server is
/// reached by URL, whose keys are sent in headers of these names. Output: Ok, or the refusal.
pub(crate) fn keys(names: &[String], url: bool) -> Result<(), Refusal> {
    if names.len() > KEYS_PER_SERVER {
        return Err(refused("mcp_key_limit"));
    }
    for (at, name) in names.iter().enumerate() {
        if !key_name(name) {
            return Err(refused("mcp_key_name_invalid"));
        }
        let sent = header(name);
        if url && (OWN_HEADERS.contains(&sent.as_str()) || sent.starts_with("proxy-")) {
            return Err(refused("mcp_key_header"));
        }
        let same = |other: &String| other == name || (url && header(other) == sent);
        if names[..at].iter().any(same) {
            return Err(refused("mcp_key_duplicate"));
        }
    }
    Ok(())
}

/// Checks what a server runs or where it is, as it is saved, approved and launched. Input:
/// the program and its arguments, or the address. Output: Ok for exactly one of the two in a
/// shape a harness takes as written and with no key in it, or the refusal, which never holds
/// any of the input.
pub(crate) fn form(runs: Option<&[String]>, url: Option<&str>) -> Result<(), Refusal> {
    let words: Vec<&str> = match (runs, url) {
        (Some(runs), None) => runs.iter().map(String::as_str).collect(),
        (None, Some(url)) => [url].into(),
        _ => return Err(refused("mcp_server_empty")),
    };
    if words
        .iter()
        .any(|word| word.chars().any(hidden) || word.contains("${"))
    {
        return Err(refused("mcp_text_refused"));
    }
    if has_key(&words) {
        return Err(refused("mcp_looks_like_key"));
    }
    match url {
        Some(url) => address(url),
        None => command(&words),
    }
}

fn command(words: &[&str]) -> Result<(), Refusal> {
    let Some((program, args)) = words.split_first() else {
        return Err(refused("mcp_server_empty"));
    };
    if program.len() > PROGRAM_BYTES_MAX || !full_path(program) {
        return Err(refused("mcp_command_invalid"));
    }
    let bytes: usize = words.iter().map(|word| word.len()).sum();
    if args.len() > ARGS_MAX
        || bytes > LINE_BYTES_MAX
        || args
            .iter()
            .any(|arg| arg.trim().is_empty() || arg.len() > ARG_BYTES_MAX)
    {
        return Err(refused("mcp_args_invalid"));
    }
    Ok(())
}

fn full_path(program: &str) -> bool {
    let bytes = program.as_bytes();
    program.starts_with('/')
        || (bytes.len() > 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\')
}

/// The parts of an address as written: whether it is https, its host without brackets,
/// whether it was in brackets and its port.
type Parts<'a> = (bool, &'a str, bool, Option<&'a str>);

fn parts(url: &str) -> Result<Parts<'_>, Refusal> {
    let invalid = || refused("mcp_url_invalid");
    if url.len() > URL_BYTES_MAX || url.contains(['\\', ' ']) {
        return Err(invalid());
    }
    let (secure, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
        (Some(rest), _) => (true, rest),
        (_, Some(rest)) => (false, rest),
        _ => return Err(invalid()),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, port) = match authority.strip_prefix('[') {
        Some(inside) => {
            let (host, after) = inside.split_once(']').ok_or_else(invalid)?;
            match after.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None if after.is_empty() => (host, None),
                None => return Err(invalid()),
            }
        }
        None => match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        },
    };
    let bracketed = authority.starts_with('[');
    let named = !host.is_empty()
        && host.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-') || (bracketed && b == b':')
        });
    if !named || port.is_some_and(|port| port.parse::<u16>().is_err()) {
        return Err(invalid());
    }
    Ok((secure, host, bracketed, port))
}

/// An https address, or a plain http one of this computer, with no user or password in it.
fn address(url: &str) -> Result<(), Refusal> {
    let (secure, host, _, port) = parts(url)?;
    let invalid = || refused("mcp_url_invalid");
    if !secure && !this_computer(host) {
        return Err(invalid());
    }
    if this_computer(host)
        && port
            .and_then(|port| port.parse().ok())
            .is_some_and(port_kept)
    {
        return Err(refused("mcp_port_reserved"));
    }
    Ok(())
}

/// Checks an address that keys are sent to, which [`form`] took. Every launch holds it to
/// this rule, so one it would leave out is refused: a part after `#`, a dot after the name, a
/// number not written as four decimal parts or standing for another, one no server is at, a
/// number of this computer other than `127.0.0.1`, an `xn--` part that is not a coded name,
/// or a port that is kept on this computer or a private network.
pub(crate) fn keyed(url: &str) -> Result<(), Refusal> {
    let unkeyed = || refused("mcp_url_unkeyed");
    let (secure, host, bracketed, port) = parts(url)?;
    let digits = port.is_none_or(|port| port.bytes().all(|byte| byte.is_ascii_digit()));
    let elsewhere_here = host.starts_with("127.") && host != "127.0.0.1" && this_computer(host);
    if url.contains('#') || !digits || elsewhere_here || !host.split('.').all(coded_well) {
        return Err(unkeyed());
    }
    let port = port.and_then(|port| port.parse().ok());
    let port: u16 = port.unwrap_or(if secure { 443 } else { 80 });
    let near = match leads(host, bracketed) {
        Leads::Nowhere => return Err(unkeyed()),
        Leads::Near => true,
        Leads::Name => host.eq_ignore_ascii_case("localhost"),
        Leads::Public => false,
    };
    if near && port_kept(port) {
        return Err(refused("mcp_port_reserved"));
    }
    Ok(())
}

/// Whether one part of a host name either does not begin with `xn--` or goes on with
/// Punycode for characters outside ASCII, none of them a control or a space.
fn coded_well(label: &str) -> bool {
    let Some((mark, coded)) = label.split_at_checked(4) else {
        return true;
    };
    if !mark.eq_ignore_ascii_case("xn--") {
        return true;
    }
    let (plain, digits) = coded.rsplit_once('-').unwrap_or(("", coded));
    !digits.is_empty() && punycode_reads(plain.len(), digits.bytes()).is_some()
}

/// Reads the Punycode digits of a name, as RFC 3492 gives them. Inputs: how many plain
/// characters stand before them and the digits. Output: none when they name no character.
fn punycode_reads(plain: usize, mut digits: impl ExactSizeIterator<Item = u8>) -> Option<()> {
    const BASE: u32 = 36;
    const MOST: u32 = 26;
    let (mut code, mut at, mut bias) = (128_u32, 0_u32, 72_u32);
    let mut length = u32::try_from(plain).ok()?;
    while digits.len() > 0 {
        let (before, mut weight, mut place) = (at, 1_u32, BASE);
        loop {
            let digit = char::from(digits.next()?).to_digit(BASE)?;
            let digit = match digit {
                0..10 => digit + MOST,
                _ => digit - 10,
            };
            at = at.checked_add(digit.checked_mul(weight)?)?;
            let least = place.saturating_sub(bias).clamp(1, MOST);
            if digit < least {
                break;
            }
            weight = weight.checked_mul(BASE - least)?;
            place = place.checked_add(BASE)?;
        }
        length = length.checked_add(1)?;
        bias = adapted(at - before, length, before == 0);
        code = code.checked_add(at / length)?;
        at %= length;
        let named = char::from_u32(code)?;
        if named.is_control() || named.is_whitespace() {
            return None;
        }
        at += 1;
    }
    Some(())
}

/// The bias after one character, as RFC 3492 adapts it.
fn adapted(step: u32, length: u32, first: bool) -> u32 {
    let mut step = step / if first { 700 } else { 2 };
    step += step / length;
    let mut turns = 0;
    while step > 455 {
        step /= 35;
        turns += 36;
    }
    turns + 36 * step / (step + 38)
}

fn this_computer(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    let loopback = parts.len() == 4
        && parts[0] == "127"
        && parts.iter().all(|part| part.parse::<u8>().is_ok());
    host == "localhost" || host == "::1" || loopback
}

/// Controls, and the characters a reader cannot see or that reorder what is read.
fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00ad}'
                | '\u{034f}'
                | '\u{061c}'
                | '\u{115f}'
                | '\u{1160}'
                | '\u{17b4}'
                | '\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fffb}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}

/// Whether any word holds what looks like a key: a known service's key, a signed token, a
/// private key, a password inside an address, or a value given to a setting named for one.
fn has_key(words: &[&str]) -> bool {
    let pairs = words
        .windows(2)
        .any(|pair| pair[0].starts_with('-') && secret_name(pair[0]) && secret_value(pair[1]));
    pairs
        || words.iter().any(|word| {
            word.contains("PRIVATE KEY")
                || has_password(word)
                || word
                    .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
                    .any(known_key)
                || word.split(['?', '&', ';']).any(|part| {
                    part.split_once(['=', ':'])
                        .is_some_and(|(name, value)| secret_name(name) && secret_value(value))
                })
        })
}

/// Whether an address anywhere in a word names a password before its host.
fn has_password(word: &str) -> bool {
    word.split("://").skip(1).any(|rest| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        authority.rsplit_once('@').is_some_and(|(user, _)| {
            user.split_once(':')
                .is_some_and(|(_, password)| !password.is_empty())
        })
    })
}

fn known_key(token: &str) -> bool {
    let amazon = token.len() == 20
        && (token.starts_with("AKIA") || token.starts_with("ASIA"))
        && token
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    let signed = token.len() >= 30 && token.starts_with("eyJ") && token.matches('.').count() == 2;
    amazon
        || signed
        || KEYS
            .iter()
            .any(|(prefix, least)| token.len() >= *least && token.starts_with(prefix))
}

fn secret_name(name: &str) -> bool {
    let name = name.trim().trim_start_matches('-').to_ascii_lowercase();
    name == "key" || name == "pass" || SECRET_NAMES.iter().any(|end| name.ends_with(end))
}

/// Whether a value could be a key itself, not a path, a flag or a short word.
fn secret_value(value: &str) -> bool {
    let value = value.trim();
    let value = value.strip_prefix("Bearer ").unwrap_or(value).trim();
    value.len() >= 8 && !value.starts_with(['/', '.', '~', '-', '$'])
}
