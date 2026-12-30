use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

/// How long a port is asked whether something listens on it.
const LISTENED_WAIT: Duration = Duration::from_millis(200);

/// Where the next relay of this process starts looking in the relay ports, so relays
/// started one after another do not all try the same taken ports first.
static NEXT_RELAY_PORT: AtomicUsize = AtomicUsize::new(0);

/// A non-blocking listener on 127.0.0.1 on a port of [`kernel_sandbox::ports::RELAY_PORTS`],
/// whose whole block every Open-network sandbox denies binding, so no agent can take it.
/// The first pass binds without `SO_REUSEADDR`, so a wildcard listener of this user counts
/// as holding a port; only when all are held does a second pass take one that is merely
/// closing. A listener of the first pass is then kept rebindable, so that on Linux too its
/// closed connections do not hold the port against the second pass. Output: the listener and
/// its port.
pub(super) fn listening() -> std::io::Result<(TcpListener, u16)> {
    let block = kernel_sandbox::ports::RELAY_PORTS;
    let ports: Vec<u16> = block.clone().collect();
    let process = usize::try_from(std::process::id()).unwrap_or(0);
    let start = NEXT_RELAY_PORT
        .fetch_add(1, Ordering::SeqCst)
        .wrapping_add(process);
    let exclusive = |address| {
        let listener = kernel_processes::spawn_gate::bind_tcp_std_exclusive(address)?;
        kernel_processes::spawn_gate::keep_port_rebindable(&listener)?;
        Ok(listener)
    };
    let listener = first_bound(&ports, start, exclusive).or_else(|error| match error.kind() {
        ErrorKind::AddrInUse => first_bound(&ports, start, closing_bound),
        _ => Err(error),
    })?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    assert!(block.contains(&port));
    Ok((listener, port))
}

/// Binds a port that only closing connections still hold, which the exclusive bind refuses
/// for as long as the system keeps them: every ended relay that served a request leaves
/// its port so. A port something listens on, a wildcard listener included, is left alone.
/// Input: the address. Output: the listener, or `AddrInUse` for a listened port.
pub(super) fn closing_bound(address: SocketAddr) -> std::io::Result<TcpListener> {
    match TcpStream::connect_timeout(&address, LISTENED_WAIT) {
        Ok(_) => Err(ErrorKind::AddrInUse.into()),
        Err(_) => kernel_processes::spawn_gate::bind_tcp_std(address),
    }
}

/// The listener `bind` gives on 127.0.0.1 for the first of `ports`, going round from
/// `start`, skipping a port some socket already holds (`AddrInUse`), one the system keeps
/// from this user, as a Windows excluded port range does (`PermissionDenied`), and one it
/// cannot give (`AddrNotAvailable`). Inputs: the ports, at least one, where to start and
/// the bind. Output: the listener, the first other bind error, or `AddrInUse` saying every
/// model relay port is taken.
pub(super) fn first_bound(
    ports: &[u16],
    start: usize,
    bind: impl Fn(SocketAddr) -> std::io::Result<TcpListener>,
) -> std::io::Result<TcpListener> {
    assert!(!ports.is_empty());
    let skipped = |error: &std::io::Error| {
        [
            ErrorKind::AddrInUse,
            ErrorKind::PermissionDenied,
            ErrorKind::AddrNotAvailable,
        ]
        .contains(&error.kind())
    };
    ports
        .iter()
        .cycle()
        .skip(start % ports.len())
        .take(ports.len())
        .map(|port| bind(SocketAddr::from((Ipv4Addr::LOCALHOST, *port))))
        .find(|bound| !bound.as_ref().is_err_and(skipped))
        .unwrap_or_else(|| {
            Err(std::io::Error::new(
                ErrorKind::AddrInUse,
                "every model relay port is taken",
            ))
        })
}
