//! The relay in front of the MCP servers of one launch that are reached by address with
//! saved keys. The agent is given the relay's address and a token for each server; the
//! relay adds the keys and sends the request to the address the owner saved.

use super::forward::{Curl, curl_command};
use super::mask::Mask;
use super::place::{Outside, Place};
use super::reply::{answered, written_head};
use super::request::{Incoming, read_body_within, read_head_of};
use super::{Door, Harness, Refused, Serves, Slot, UNAVAILABLE};
use kernel_security::relay_token::RelayToken;
use kernel_security::secret::Piece::{self, Escaped, Plain};
use kernel_security::secret::{SecretString, sized};
use std::io::{self, BufReader, Read, Write as _};
use std::net::TcpStream;
use std::path::Path;
use std::process::ChildStdout;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The most requests one server is asked at once, its open streams among them, so none of
/// them takes another server's place.
pub(super) const SERVER_REQUESTS_MAX: usize = 16;
/// The most callers that have shown no token yet.
const STRANGERS_MAX: usize = 16;
const BODY_BYTES_MAX: usize = 16 << 20;
/// The most bytes of one reply or stream.
const REPLY_BYTES_MAX: usize = 512 << 20;
/// The seconds one request and its reply or stream may take.
const STREAM_SECS: &str = "21600";
const METHODS: [&str; 3] = ["GET", "POST", "DELETE"];
/// The request headers that reach a server, beside those of the protocol's own names.
const REQUEST_KEPT: [&str; 4] = ["accept", "content-type", "last-event-id", "user-agent"];
/// The reply headers that reach the agent, beside those of the protocol's own names.
const REPLY_KEPT: [&str; 5] = [
    "cache-control",
    "content-length",
    "content-type",
    "date",
    "retry-after",
];
/// What the names of the protocol's own headers start with.
const PROTOCOL: &str = "mcp-";
/// The header whose value is sent as a bearer token.
const BEARER: &str = "authorization";

const KEY_REFUSED: Refused = Refused::Said(403, "The MCP server refused the key saved for it.");
const REDIRECTED: Refused = Refused::Said(
    502,
    "The MCP server redirects to another address. A saved key is sent only to the address it was saved for.",
);
const UNREACHED: Refused = Refused::Said(502, "The MCP server could not be reached.");
const ADDRESS: Refused = Refused::Said(
    502,
    "The MCP server's name leads to no public address, so no key was sent.",
);
const ENCODED: Refused = Refused::Said(
    502,
    "The MCP server answered in an encoding that is not passed on.",
);
const BUSY: Refused = Refused::Said(503, "Too many requests to this MCP server are open.");

/// An MCP server and the saved keys its requests are sent with, each under its header.
pub(in crate::agents) struct Guarded {
    pub(in crate::agents) name: String,
    pub(in crate::agents) url: String,
    pub(in crate::agents) keys: Vec<(String, SecretString)>,
}

/// One server as its relay holds it.
pub(in crate::agents) struct Behind {
    name: String,
    place: Place,
    keys: Vec<(String, SecretString)>,
    mask: Mask,
    token: RelayToken,
    asked: AtomicUsize,
}

impl Behind {
    /// Readies a server for the relay. Output: it, or why it can't be, as the end of a
    /// sentence.
    pub(in crate::agents) fn of(server: Guarded) -> Result<Self, &'static str> {
        let place = Place::of(&server.url).ok_or("no key is sent to its address")?;
        let mask = Mask::of(server.keys.iter().map(|(_, value)| value))
            .ok_or("a key of it is shorter than 16 characters, too short to keep from agents")?;
        let token = RelayToken::mint().map_err(|_| "its token could not be made")?;
        Ok(Self {
            name: server.name,
            place,
            keys: server.keys,
            mask,
            token,
            asked: AtomicUsize::new(0),
        })
    }

    pub(in crate::agents) fn name(&self) -> &str {
        &self.name
    }

    /// Whether a header reaches the server as the agent sent it: one a client of the
    /// protocol sends, never one a saved key is sent in.
    fn passes(&self, name: &str) -> bool {
        let plain = |name: &str| name.to_ascii_lowercase().replace('_', "-");
        (REQUEST_KEPT.contains(&name) || name.starts_with(PROTOCOL))
            && !self.keys.iter().any(|(key, _)| plain(key) == plain(name))
    }

    /// The curl config of one request, which goes only to curl's stdin. Inputs: the request,
    /// the addresses it may connect to, how the host reaches the server and the path of the
    /// body. Output: the bytes, or none when a part does not fit one.
    fn config(
        &self,
        incoming: &Incoming,
        pin: Option<&str>,
        outside: &Outside,
        body: Option<&Path>,
    ) -> Option<Vec<u8>> {
        let mut config: Vec<Piece> = vec![
            Plain("url = \""),
            Escaped(self.place.url()),
            Plain("\"\nrequest = \""),
            Escaped(&incoming.method),
            Plain("\"\nheader = \"Expect:\"\n"),
        ];
        if let Some(pin) = pin {
            config.extend([Plain("resolve = \""), Escaped(pin), Plain("\"\n")]);
        }
        for (name, value) in &incoming.headers {
            if self.passes(name) {
                let line = [Escaped(name), Plain(": "), Escaped(value)];
                config.push(Plain("header = \""));
                config.extend(line);
                config.push(Plain("\"\n"));
            }
        }
        for (name, value) in &self.keys {
            let before = match name.eq_ignore_ascii_case(BEARER) {
                true => ": Bearer ",
                false => ": ",
            };
            config.extend([Plain("header = \""), Escaped(name), Plain(before)]);
            config.extend([Escaped(value.expose()), Plain("\"\n")]);
        }
        if let Some(path) = body {
            let path = path.to_str()?;
            config.extend([Plain("data-binary = \"@"), Escaped(path), Plain("\"\n")]);
        }
        #[cfg(test)]
        if let Some(trusted) = &outside.trusted {
            let trusted = trusted.to_str()?;
            config.extend([Plain("cacert = \""), Escaped(trusted), Plain("\"\n")]);
        }
        let _ = outside;
        sized(&config)
    }

    /// Gives the server's answer to the harness, its keys covered. Inputs: curl's output and
    /// the harness's connection. Output: Ok, or what the harness is refused with.
    fn deliver(&self, output: ChildStdout, caller: &mut Harness) -> Result<(), Refused> {
        let hearing = caller
            .socket()
            .try_clone()
            .map_err(|_| Refused::Status(500))?;
        let mut output = BufReader::new(Watched {
            output,
            caller: hearing,
            silent: true,
        });
        let (status, headers) = answered(&mut output).map_err(|_| UNREACHED)?;
        match status {
            401 => return Err(KEY_REFUSED),
            300..=399 => return Err(REDIRECTED),
            _ => {}
        }
        let named = |line: &str| -> (String, String) {
            let (name, value) = line.split_once(':').unwrap_or((line, ""));
            (name.to_ascii_lowercase(), value.trim().to_ascii_lowercase())
        };
        if headers.iter().any(|line| {
            let (name, value) = named(line);
            name == "content-encoding" && !["", "identity"].contains(&value.as_str())
        }) {
            return Err(ENCODED);
        }
        let kept = headers.into_iter().filter(|line| {
            let (name, _) = named(line);
            (REPLY_KEPT.contains(&name.as_str()) || name.starts_with(PROTOCOL))
                && !self.mask.finds(line)
        });
        let head = written_head(status, kept);
        if caller.write_all(head.as_bytes()).is_ok() {
            self.mask.pour(&mut output, caller, REPLY_BYTES_MAX);
        }
        Ok(())
    }
}

/// Curl's output, read only while the harness is still there to be given it.
struct Watched {
    output: ChildStdout,
    caller: TcpStream,
    /// Whether the harness has sent nothing since its request.
    silent: bool,
}

impl Watched {
    /// Waits for output. Output: Ok once there is some or it ended, or `ConnectionAborted`
    /// when the harness closed its connection first.
    #[cfg(unix)]
    fn ready(&mut self) -> io::Result<()> {
        use kernel_processes::fd_wait;
        use rustix::event::{PollFd, PollFlags};
        loop {
            let mut fds = vec![PollFd::new(&self.output, PollFlags::IN)];
            if self.silent {
                fds.push(PollFd::new(&self.caller, PollFlags::IN));
            }
            fd_wait::ready(&mut fds, None)?;
            if !fds[0].revents().is_empty() {
                return Ok(());
            }
            match self.caller.peek(&mut [0]) {
                Ok(1..) => self.silent = false,
                _ => return Err(io::ErrorKind::ConnectionAborted.into()),
            }
        }
    }

    #[cfg(not(unix))]
    fn ready(&mut self) -> io::Result<()> {
        let _ = (&self.caller, &mut self.silent);
        Ok(())
    }
}

impl Read for Watched {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.ready()?;
        self.output.read(buffer)
    }
}

/// One place among a server's requests, given back when it is dropped.
struct Asking<'a>(&'a AtomicUsize);

impl<'a> Asking<'a> {
    fn one(asked: &'a AtomicUsize) -> Option<Self> {
        let more = |now: usize| (now < SERVER_REQUESTS_MAX).then_some(now + 1);
        asked
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, more)
            .is_ok()
            .then(|| Self(asked))
    }
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        let before = self.0.fetch_sub(1, Ordering::AcqRel);
        assert!(before > 0);
    }
}

/// The servers of one launch behind its relay.
struct Servers {
    behind: Vec<Behind>,
    outside: Outside,
}

impl Serves for Servers {
    fn answer(
        &self,
        reader: &mut BufReader<Harness>,
        caller: &mut Harness,
        slot: &Slot,
    ) -> Result<(), Refused> {
        let Slot { shared, id } = slot;
        let mut incoming = read_head_of(reader, &METHODS)?;
        let shown = incoming.headers.iter().find(|(name, _)| name == BEARER);
        let shown = shown.and_then(|(_, value)| value.strip_prefix("Bearer "));
        let shown = shown.ok_or(Refused::Status(401))?;
        let mut held = self.behind.iter();
        let Some(server) = held.find(|server| server.token.matches(shown)) else {
            return Err(401.into());
        };
        shared.connections.authorize(*id);
        if incoming.target.strip_prefix('/') != Some(server.name.as_str()) {
            return Err(404.into());
        }
        let _asking = Asking::one(&server.asked).ok_or(BUSY)?;
        incoming.body = read_body_within(reader, &incoming.headers, BODY_BYTES_MAX)?;
        let pin = server
            .place
            .pin(&self.outside, || shared.stopping())
            .map_err(|error| match error.kind() {
                io::ErrorKind::PermissionDenied => ADDRESS,
                _ => UNREACHED,
            })?;
        let mut command = curl_command(server.place.scheme(), STREAM_SECS);
        let curl = Curl::configured(&mut command, &incoming.body, |at| {
            server.config(&incoming, pin.as_deref(), &self.outside, at)
        })?;
        curl.relay(shared, *id, &incoming.body, |output| {
            server.deliver(output, caller)
        })
    }
}

/// A host-owned relay on 127.0.0.1 for the MCP servers of one agent launch whose keys stay
/// with the host. Dropping it ends every open request, and its tokens with it.
pub(in crate::agents) struct ServerRelay {
    door: Door,
    servers: Arc<Servers>,
}

impl ServerRelay {
    /// Starts the relay. Input: the servers, each under a name of its own. Output: it, or
    /// the refusal of the listener.
    pub(in crate::agents) fn start(behind: Vec<Behind>) -> Result<Self, &'static str> {
        Self::reaching(behind, Outside::system())
    }

    pub(super) fn reaching(behind: Vec<Behind>, outside: Outside) -> Result<Self, &'static str> {
        if behind.is_empty() {
            return Err(UNAVAILABLE);
        }
        let most = behind.len() * SERVER_REQUESTS_MAX + STRANGERS_MAX;
        let servers = Arc::new(Servers { behind, outside });
        let door = Door::open(Arc::clone(&servers) as Arc<dyn Serves>, most)?;
        Ok(Self { door, servers })
    }

    pub(in crate::agents) fn port(&self) -> u16 {
        self.door.port
    }

    /// What the agent is given of each server: its name, the relay's address for it and the
    /// token its requests carry as a bearer token.
    pub(in crate::agents) fn given(&self) -> impl Iterator<Item = (&str, String, &str)> {
        let port = self.door.port;
        self.servers.behind.iter().map(move |server| {
            let address = format!("http://127.0.0.1:{port}/{}", server.name);
            (server.name.as_str(), address, server.token.as_str())
        })
    }
}
