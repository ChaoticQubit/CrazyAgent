use super::Shared;
use super::address::Upstream;
use super::connections::stop;
use super::reply::relay_reply;
use super::request::{Incoming, KeyHeader};
use kernel_security::secret::Piece::{self, Escaped, Plain};
use kernel_security::secret::{SecretString, sized, wipe};
use std::io::{BufReader, PipeReader, PipeWriter, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// The refusal of a request that does not fit a curl config.
const REQUEST_REFUSED: &str = "agents_key_relay_request";
pub(super) const CURL: &str = "/usr/bin/curl";
const UPSTREAM_CONNECT_SECS: &str = "15";
const UPSTREAM_TIME_SECS: &str = "1800";
const REQUEST_DROPPED: [&str; 15] = [
    "host",
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authorization",
    "transfer-encoding",
    "content-length",
    "expect",
    "te",
    "trailer",
    "upgrade",
    "accept-encoding",
    "x-api-key",
    "authorization",
    "x-goog-api-key",
];

/// Whether curl can inherit the pipe that carries each request body. Where it cannot, no
/// relay starts, so no body is ever written to disk.
pub(super) fn supported() -> Option<()> {
    cfg!(unix).then_some(())
}

/// Builds the curl config for one forwarded request, which goes only to curl's stdin: the
/// provider URL, method, the harness's headers minus hop-by-hop, encoding and key headers,
/// the real key in the header form the harness used, and the body file.
/// Output: the config bytes, or `agents_key_relay_request`.
pub(super) fn upstream_config(
    upstream: &Upstream,
    incoming: &Incoming,
    scheme: KeyHeader,
    key: &SecretString,
    body: Option<&Path>,
) -> Result<Vec<u8>, &'static str> {
    let body = match body {
        Some(path) => Some(path.to_str().ok_or(REQUEST_REFUSED)?),
        None => None,
    };
    let key_opening = match scheme {
        KeyHeader::XApiKey => "header = \"x-api-key: ",
        KeyHeader::Bearer => "header = \"Authorization: Bearer ",
        KeyHeader::XGoogApiKey => "header = \"x-goog-api-key: ",
    };
    let mut config: Vec<Piece> = Vec::new();
    let url = [Escaped(&upstream.origin), Escaped(&incoming.target)];
    config.push(Plain("url = \""));
    config.extend(url);
    config.push(Plain("\"\nrequest = \""));
    config.push(Escaped(&incoming.method));
    config.push(Plain("\"\nheader = \"Expect:\"\n"));
    let passed = incoming
        .headers
        .iter()
        .filter(|(name, _)| !REQUEST_DROPPED.iter().any(|dropped| dropped == name));
    for (name, value) in passed {
        let line = [Escaped(name), Plain(": "), Escaped(value)];
        config.push(Plain("header = \""));
        config.extend(line);
        config.push(Plain("\"\n"));
    }
    config.push(Plain(key_opening));
    config.push(Escaped(key.expose()));
    config.push(Plain("\"\n"));
    if let Some(path) = body {
        config.push(Plain("data-binary = \"@"));
        config.push(Escaped(path));
        config.push(Plain("\"\n"));
    }
    sized(&config).ok_or(REQUEST_REFUSED)
}

/// Builds the curl command for the provider without running it: no `.curlrc`, no
/// redirects, only the upstream's scheme, streaming output with the reply headers first,
/// and a cleared environment. Its arguments and environment hold no URL, header or key.
pub(super) fn upstream_command(upstream: &Upstream) -> Command {
    let only = format!("={}", upstream.scheme);
    let arguments = [
        "-q",
        "--silent",
        "--no-buffer",
        "--include",
        "--globoff",
        "--proto",
        &only,
        "--max-redirs",
        "0",
        "--connect-timeout",
        UPSTREAM_CONNECT_SECS,
        "--max-time",
        UPSTREAM_TIME_SECS,
        "--config",
        "-",
    ];
    let mut curl = Command::new(CURL);
    curl.args(arguments).current_dir("/");
    curl.env_clear().env("PATH", "/usr/bin:/bin");
    curl.stdin(Stdio::piped()).stdout(Stdio::piped());
    curl.stderr(Stdio::null());
    curl
}

/// One running curl with the config still to be given to its stdin and, for a request with
/// a body, the pipe it reads the body from. A body goes on a pipe curl inherits at its own
/// number and reads as `/dev/fd/<n>`, so it is never written to disk, where an agent's temp
/// folder grant could read or rewrite it.
pub(super) struct Curl {
    child: Child,
    config: Vec<u8>,
    body: Option<PipeWriter>,
}

impl Curl {
    /// Starts curl for one checked request. Output: it, or 500, 400 or 502.
    pub(super) fn start(
        shared: &Shared,
        incoming: &Incoming,
        scheme: KeyHeader,
    ) -> Result<Self, u16> {
        let (reader, body) = body_pipe(&incoming.body)?.unzip();
        let path = reader.as_ref().map(handed_path);
        let at = path.as_deref();
        let mut config = upstream_config(&shared.upstream, incoming, scheme, &shared.key, at)
            .map_err(|_| 400_u16)?;
        let started = spawn(&mut upstream_command(&shared.upstream), reader);
        let child = started.map_err(|_| {
            wipe(&mut config);
            502_u16
        })?;
        Ok(Self {
            child,
            config,
            body,
        })
    }

    /// Hands the running curl to the connection `id`, gives it its config and body and
    /// streams its answer to the harness. The config is wiped as soon as it is written or
    /// dropped. Output: Ok, or 502.
    pub(super) fn relay(
        self,
        shared: &Shared,
        id: u64,
        request_body: &[u8],
        stream: &mut TcpStream,
    ) -> Result<(), u16> {
        let Self {
            mut child,
            mut config,
            body,
        } = self;
        let input = child.stdin.take();
        let output = child.stdout.take();
        if let Err(child) = shared.connections.attach(id, child, || shared.stopping()) {
            wipe(&mut config);
            stop(child);
            return Err(502);
        }
        let configured = input.is_some_and(|mut input| input.write_all(&config).is_ok());
        wipe(&mut config);
        let fed = configured && body.is_none_or(|mut pipe| pipe.write_all(request_body).is_ok());
        let answered = match output {
            Some(output) if fed => relay_reply(&mut BufReader::new(output), stream),
            _ => Err(502),
        };
        shared.connections.finish(id);
        answered
    }
}

/// The pipe for a request body, or none for an empty one. Output: it, or 500.
fn body_pipe(body: &[u8]) -> Result<Option<(PipeReader, PipeWriter)>, u16> {
    if body.is_empty() {
        return Ok(None);
    }
    match kernel_processes::spawn_gate::guarded(std::io::pipe) {
        Ok(ends) => Ok(Some(ends)),
        Err(_) => Err(500),
    }
}

/// The path curl reads a request body from: the body pipe's read end, at the number curl
/// inherits it under.
#[cfg(unix)]
fn handed_path(reader: &PipeReader) -> PathBuf {
    let number = std::os::fd::AsRawFd::as_raw_fd(reader);
    Path::new("/dev/fd").join(number.to_string())
}

#[cfg(not(unix))]
fn handed_path(_reader: &PipeReader) -> PathBuf {
    unreachable!("no relay starts where curl cannot inherit the body pipe")
}

/// Starts curl under the spawn gate, holding the body pipe's read end, when there is one,
/// at its own number, so no other child ever holds it.
#[cfg(unix)]
fn spawn(command: &mut Command, reader: Option<PipeReader>) -> std::io::Result<Child> {
    match reader {
        Some(reader) => kernel_processes::spawn_gate::spawn_handing(command, reader.into()),
        None => kernel_processes::spawn_gate::spawn(command),
    }
}

#[cfg(not(unix))]
fn spawn(_command: &mut Command, _reader: Option<PipeReader>) -> std::io::Result<Child> {
    unreachable!("no relay starts where curl cannot inherit the body pipe")
}
