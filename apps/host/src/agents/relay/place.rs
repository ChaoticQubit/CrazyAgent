use kernel_sandbox::grants::reserved_port;
use kernel_sandbox::model_proxy::public_address;
use kernel_security::net::{Query, pinned, target};
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr};
use std::time::{Duration, Instant};
use url::{Host, Url};

/// How long a name lookup may take.
const LOOKUP_TIME: Duration = Duration::from_secs(10);
/// How often a running lookup looks whether its relay is stopping.
const LOOKUP_STEP: Duration = Duration::from_millis(100);

/// A lookup of a host name and port that stands in for the system's.
pub(super) type Lookup = fn(&str, u16) -> io::Result<Vec<IpAddr>>;

/// How the host reaches a server that is not named by an address of its own.
#[derive(Clone)]
pub(super) struct Outside {
    /// None for the system's lookup.
    pub(super) lookup: Option<Lookup>,
    pub(super) may: fn(IpAddr) -> bool,
    /// The certificate a server is trusted by instead of the system's.
    #[cfg(test)]
    pub(super) trusted: Option<std::path::PathBuf>,
}

impl Outside {
    /// The system's lookup, and public addresses alone.
    pub(super) fn system() -> Self {
        Self {
            lookup: None,
            may: public_address,
            #[cfg(test)]
            trusted: None,
        }
    }
}

/// Where one server is, as the owner saved it: the one scheme, host, port, path and query a
/// request to it is sent to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place(Url);

/// Whether an address of another computer may be reached when the owner saved it as a
/// number: a public one, or one of a private network, never a link-local or a cloud's
/// metadata one.
fn saved_number_allowed(address: IpAddr) -> bool {
    let private = match address {
        IpAddr::V4(ip) => {
            let [first, second, ..] = ip.octets();
            ip.is_private() || (first == 100 && (64..128).contains(&second))
        }
        IpAddr::V6(ip) => ip.is_unique_local(),
    };
    public_address(address) || (private && !kernel_common::net::metadata_address(address))
}

/// Whether a saved address writes its numbered IPv4 host as four decimal parts, so the
/// number reached is the one that is read.
fn written_plainly(saved: &str, address: Ipv4Addr) -> bool {
    let after = saved.split_once("://").map_or("", |(_, rest)| rest);
    let host = after.split(['/', '?', '#', ':']).next();
    host == Some(address.to_string().as_str())
}

impl Place {
    /// Reads a saved address. Output: it, or none for one no key may be sent to: neither
    /// https nor http to this computer, with a user, password or fragment, on a port of this
    /// computer or of a private network that is kept from agents, a number that is neither
    /// public nor private, an IPv4 number not written as four decimal parts, an IPv6 number
    /// that stands for an IPv4 one, or a name with a dot at its end.
    pub(super) fn of(saved: &str) -> Option<Self> {
        let found = target(saved, Query::Allowed).ok()?;
        let port = found.url.port_or_known_default()?;
        let number = match found.url.host()? {
            Host::Domain(name) if name.ends_with('.') => return None,
            Host::Domain(_) => None,
            Host::Ipv4(ip) if !written_plainly(saved, ip) => return None,
            Host::Ipv4(ip) => Some(IpAddr::V4(ip)),
            Host::Ipv6(ip) => {
                let own = ip.is_loopback() || ip.is_unique_local();
                if !own && ip.segments()[0] & 0xe000 != 0x2000 {
                    return None;
                }
                Some(IpAddr::V6(ip))
            }
        };
        let allowed = found.loopback || number.is_none_or(saved_number_allowed);
        let near = found.loopback || number.is_some_and(|ip| !public_address(ip));
        (allowed && !(near && reserved_port(port))).then_some(Self(found.url))
    }

    pub(super) fn url(&self) -> &str {
        self.0.as_str()
    }

    pub(super) fn scheme(&self) -> &str {
        self.0.scheme()
    }

    /// The addresses a request may connect to, as curl's `resolve` takes them. A name is
    /// looked up once and refused when any address it gives is not public, so it never leads
    /// to this computer or a private network. Inputs: how the host reaches it and whether the
    /// relay is stopping. Output: the line, none when the address is a number, or the failure.
    pub(super) fn pin(
        &self,
        outside: &Outside,
        stopping: impl Fn() -> bool,
    ) -> io::Result<Option<String>> {
        let port = self.0.port_or_known_default();
        let port = port.expect("a saved address has a port");
        if self.0.host_str() == Some("localhost") {
            return Ok(Some(format!("localhost:{port}:127.0.0.1")));
        }
        let refused = || io::Error::from(ErrorKind::PermissionDenied);
        if matches!(self.0.host(), Some(Host::Ipv4(_) | Host::Ipv6(_))) {
            return Ok(None);
        }
        let asked = |name: &str, port: u16| {
            let found = match outside.lookup {
                Some(lookup) => lookup(name, port)?,
                None => looked_up(name, port, stopping)?,
            };
            match found.iter().all(|address| (outside.may)(*address)) {
                true => Ok(found),
                false => Err(refused()),
            }
        };
        pinned(&self.0, port, asked, refused)
    }
}

/// The addresses the system knows a name by. Inputs: the name, the port and whether to give
/// up. Output: them, or `TimedOut` once the time is over or it gave up.
fn looked_up(name: &str, port: u16, stopping: impl Fn() -> bool) -> io::Result<Vec<IpAddr>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let until = Instant::now() + LOOKUP_TIME;
    let found = runtime.block_on(async {
        let lookup = tokio::net::lookup_host((name, port));
        tokio::pin!(lookup);
        loop {
            match tokio::time::timeout(LOOKUP_STEP, &mut lookup).await {
                Ok(found) => return found.map(|all| all.map(|one| one.ip()).collect()),
                Err(_) if stopping() || Instant::now() >= until => {
                    return Err(ErrorKind::TimedOut.into());
                }
                Err(_) => {}
            }
        }
    });
    runtime.shutdown_background();
    found
}
