use super::{ESTABLISHED, ModelHost, Shared, cut, pump, refuse};
use kernel_processes::spawn_gate;
use kernel_security::net::address_allowed;
use std::io::{self, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::Instant;

/// The most tunnels a proxy that reaches the web keeps open at once.
pub const WEB_TUNNELS_MAX: usize = 64;

/// The ports of hosts off the model list that a proxy tunnels to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Web {
    /// Port 443 alone.
    Https,
    /// Every port.
    Any,
}

/// A lookup of a host name and port that stands in for the system's.
pub(super) type Lookup = fn(&str, u16) -> io::Result<Vec<SocketAddr>>;

/// How a proxy treats a host off its model list: which ports, how its name is looked up and
/// which of its addresses may be dialled.
#[derive(Clone, Copy)]
pub(super) struct Rule {
    pub(super) web: Web,
    pub(super) lookup: Option<Lookup>,
    pub(super) may: fn(IpAddr) -> bool,
}

impl Rule {
    /// The rule the host runs: the system's lookup and [`public_address`].
    pub(super) fn public(web: Web) -> Self {
        Self {
            web,
            lookup: None,
            may: public_address,
        }
    }

    pub(super) fn admits(&self, port: u16) -> bool {
        self.web == Web::Any || port == 443
    }
}

/// Tells whether an agent may reach `address` on the web: public unicast that is not this
/// machine, so never loopback, private, link-local or a cloud's metadata service. Input: the
/// address. Output: the answer.
pub fn public_address(address: IpAddr) -> bool {
    address_allowed(address) && super::may_dial(address)
}

/// Looks the host up once and connects only when every address it gave may be dialled, to
/// those addresses alone, so no later answer of its name is used. Inputs: the rule, the host
/// and the deadline. Output: the connection, `PermissionDenied` for a refused address, or
/// the failure.
fn open(rule: &Rule, host: &ModelHost, deadline: Instant) -> io::Result<TcpStream> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let connected = runtime.block_on(async {
        tokio::time::timeout(left, async {
            let found: Vec<SocketAddr> = match rule.lookup {
                Some(lookup) => lookup(host.name(), host.port())?,
                None => tokio::net::lookup_host((host.name(), host.port()))
                    .await?
                    .collect(),
            };
            if found.is_empty() {
                return Err(io::Error::from(io::ErrorKind::NotFound));
            }
            if !found.iter().all(|address| (rule.may)(address.ip())) {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            spawn_gate::connect_tcp(&found[..]).await
        })
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??
        .into_std()
    });
    runtime.shutdown_background();
    let stream = connected?;
    stream.set_nonblocking(false)?;
    Ok(stream)
}

/// Opens one tunnel to a web host and passes its bytes through, or refuses it: 403 for a
/// refused address, 502 for a host it cannot reach. Inputs: the client, the bytes it sent
/// after its request, the host, the rule, the proxy's shared state and the deadline.
pub(super) fn carry(
    client: TcpStream,
    rest: &[u8],
    host: &ModelHost,
    rule: &Rule,
    shared: &Shared,
    deadline: Instant,
) {
    let upstream = match open(rule, host, deadline) {
        Ok(upstream) => upstream,
        Err(error) => {
            let (status, reason) = match error.kind() {
                io::ErrorKind::PermissionDenied => ("403 Forbidden", "address_refused"),
                _ => ("502 Bad Gateway", "unreachable"),
            };
            let line = format!(
                "model_proxy_refused agent={} host={} reason={reason}",
                shared.agent,
                host.name()
            );
            refuse(shared, &client, status, &line);
            return;
        }
    };
    if (&client).write_all(ESTABLISHED).is_err() {
        return;
    }
    if (&upstream).write_all(rest).is_err() {
        cut(shared, &client, host.name(), "unreachable");
        return;
    }
    pump(client, upstream, &shared.stop);
}
