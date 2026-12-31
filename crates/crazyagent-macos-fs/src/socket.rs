//! Socket descriptors and listeners of a process, read one descriptor at a time.

use super::{LIST_MAX, LIST_SLACK, LIST_TRIES};

/// The `proc_pidfdinfo` flavor that reads one socket descriptor's `socket_fdinfo`,
/// `PROC_PIDFDSOCKETINFO` in the SDK's sys/proc_info.h; libc 0.2.191 leaves it out.
const FD_SOCKET_INFO: libc::c_int = 3;

/// The size of the SDK's `socket_fdinfo`, the same on arm64 and x86_64 (SDK 27.2).
const SOCKET_RECORD_SIZE: usize = 792;

/// Where `psi.soi_so` sits: the kernel's opaque handle of the socket.
const AT_SOCKET: usize = 160;

/// Where `psi.soi_pcb` sits: the kernel's opaque handle of the protocol control block.
const AT_BLOCK: usize = 168;

/// Where `psi.soi_proto.pri_tcp.tcpsi_ini.insi_gencnt` sits: the generation count the kernel
/// gives each new control block, so a reused handle still reads as another socket.
const AT_GENERATION: usize = 272;

/// Where `psi.soi_kind` sits in a `socket_fdinfo`: which protocol record the union holds.
const AT_KIND: usize = 256;

/// Where `psi.soi_proto.pri_tcp.tcpsi_ini.insi_lport` sits: the local port, in network
/// byte order, in the low half of an int.
const AT_LOCAL_PORT: usize = 268;

/// Where the one-byte `insi_vflag` sits: [`INI_IPV4`] and [`INI_IPV6`].
const AT_FLAGS: usize = 288;

/// Where the 16-byte IPv6 local address `insi_laddr.ina_6` sits.
const AT_ADDRESS_V6: usize = 312;

/// Where the 4-byte IPv4 local address `insi_laddr.ina_46.i46a_addr4` sits.
const AT_ADDRESS_V4: usize = 324;

/// Where `psi.soi_proto.pri_tcp.tcpsi_state` sits: the TCP state.
const AT_STATE: usize = 344;

/// `SOCKINFO_TCP`: the `soi_kind` of a TCP socket.
const KIND_TCP: i32 = 2;

/// `TSI_S_LISTEN`: the `tcpsi_state` of a listening socket.
const STATE_LISTEN: i32 = 1;

/// `INI_IPV4`: the socket's address is the IPv4 one, also on an IPv6 socket that takes IPv4.
const INI_IPV4: u8 = 1;

/// `INI_IPV6`: the socket's address is the IPv6 one.
const INI_IPV6: u8 = 2;

/// One `socket_fdinfo` as the kernel writes it, read at the fixed SDK offsets above. libc has
/// no type for it, and only ten fields are read. The size, alignment and offsets are
/// checked here at build time and against the SDK header by a test that builds a C probe.
#[repr(C, align(8))]
struct SocketRecord([u8; SOCKET_RECORD_SIZE]);

const _: () = assert!(
    std::mem::size_of::<SocketRecord>() == SOCKET_RECORD_SIZE
        && std::mem::align_of::<SocketRecord>() == 8
);

const _: () = assert!(
    AT_SOCKET + 8 <= AT_BLOCK
        && AT_BLOCK + 8 <= AT_KIND
        && AT_KIND + 4 <= AT_LOCAL_PORT
        && AT_LOCAL_PORT + 4 <= AT_GENERATION
        && AT_GENERATION + 8 <= AT_FLAGS
        && AT_FLAGS < AT_ADDRESS_V6
        && AT_ADDRESS_V6 + 16 <= AT_STATE
        && AT_ADDRESS_V4 + 4 <= AT_ADDRESS_V6 + 16
        && AT_STATE + 4 <= SOCKET_RECORD_SIZE
);

impl SocketRecord {
    /// Reads the native-endian int at `at`. Input: the offset. Output: the value.
    fn int(&self, at: usize) -> i32 {
        let mut word = [0; 4];
        word.copy_from_slice(&self.0[at..at + 4]);
        i32::from_ne_bytes(word)
    }

    /// The socket's own identity. Output: its socket handle, control block handle and
    /// generation count.
    fn identity(&self) -> [u64; 3] {
        [AT_SOCKET, AT_BLOCK, AT_GENERATION].map(|at| {
            let mut word = [0; 8];
            word.copy_from_slice(&self.0[at..at + 8]);
            u64::from_ne_bytes(word)
        })
    }

    /// Reads the record as a TCP listener on `port`. Inputs: the port. Output: its local
    /// address when it is a TCP socket in LISTEN bound to that port, IPv4 first as lsof reads
    /// a socket that takes both; none for any other socket; `InvalidData` for a listener there
    /// with neither address flag, so the caller fails closed.
    fn listening_on(&self, port: u16) -> std::io::Result<Option<std::net::IpAddr>> {
        assert_ne!(port, 0);
        if self.int(AT_KIND) != KIND_TCP || self.int(AT_STATE) != STATE_LISTEN {
            return Ok(None);
        }
        let low = u16::try_from(self.int(AT_LOCAL_PORT) & 0xffff).expect("masked to 16 bits");
        if u16::from_be(low) != port {
            return Ok(None);
        }
        let flags = self.0[AT_FLAGS];
        if flags & INI_IPV4 != 0 {
            let mut address = [0; 4];
            address.copy_from_slice(&self.0[AT_ADDRESS_V4..AT_ADDRESS_V4 + 4]);
            return Ok(Some(std::net::Ipv4Addr::from(address).into()));
        }
        if flags & INI_IPV6 != 0 {
            let mut address = [0; 16];
            address.copy_from_slice(&self.0[AT_ADDRESS_V6..AT_ADDRESS_V6 + 16]);
            return Ok(Some(std::net::Ipv6Addr::from(address).into()));
        }
        Err(std::io::Error::from(std::io::ErrorKind::InvalidData))
    }
}

/// Makes one `proc_pidinfo` list call, which answers 0 both for an empty list and for a
/// failure, told apart by `errno`. Input: the call. Output: the bytes it answered, 0 for an
/// empty list or an ended process, else the system error.
#[allow(unsafe_code)]
fn listed(call: impl FnOnce() -> libc::c_int) -> std::io::Result<usize> {
    // SAFETY: `__error` points at this thread's own `errno`.
    unsafe { *libc::__error() = 0 };
    let answered = call();
    if let Ok(bytes @ 1..) = usize::try_from(answered) {
        return Ok(bytes);
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        Some(0 | libc::ESRCH) => Ok(0),
        _ => Err(error),
    }
}

/// Lists one process's socket descriptors via `proc_pidinfo` with `PROC_PIDLISTFDS`, asked
/// again with more room while the answer fills it; a process that ended has none. No socket is
/// read. Input: the process id. Output: the descriptors, the system error, as `PermissionDenied`
/// for another user's process, or `Other` past the bound.
#[allow(unsafe_code)]
pub fn socket_descriptors(pid: libc::pid_t) -> std::io::Result<Vec<i32>> {
    let entry = std::mem::size_of::<libc::proc_fdinfo>();
    // SAFETY: no buffer is passed, so nothing is written.
    let counted = listed(|| unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0)
    })?;
    if counted == 0 {
        return Ok(Vec::new());
    }
    let mut room = counted / entry + LIST_SLACK;
    let socket = u32::try_from(libc::PROX_FDTYPE_SOCKET).expect("a small constant");
    for _ in 0..LIST_TRIES {
        if room > LIST_MAX {
            break;
        }
        let empty = libc::proc_fdinfo {
            proc_fd: 0,
            proc_fdtype: 0,
        };
        let mut fds = vec![empty; room];
        let bytes = libc::c_int::try_from(room * entry).expect("bounded by LIST_MAX");
        // SAFETY: `fds` is exactly `bytes` long and outlives the call.
        let read = listed(|| unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast(),
                bytes,
            )
        })?;
        if read == 0 {
            return Ok(Vec::new());
        }
        assert!(read.is_multiple_of(entry) && read <= room * entry);
        if read < room * entry {
            fds.truncate(read / entry);
            let sockets = fds.iter().filter(|fd| fd.proc_fdtype == socket);
            return Ok(sockets.map(|fd| fd.proc_fd).collect());
        }
        room *= 2;
    }
    Err(std::io::Error::other("the descriptor list kept growing"))
}

/// Reads one socket descriptor's record via `proc_pidfdinfo` with `PROC_PIDFDSOCKETINFO`. A
/// descriptor that is closed or no longer a socket, and a process that ended, read as none.
/// Safety contract of its one unsafe call: `record` is a local of exactly the size passed,
/// aligned as the kernel's struct, and outlives the call. Inputs: the process and descriptor.
/// Output: the record, none, or the system error for any other failure.
#[allow(unsafe_code)]
fn socket_record(pid: libc::pid_t, fd: i32) -> std::io::Result<Option<SocketRecord>> {
    let mut record = SocketRecord([0; SOCKET_RECORD_SIZE]);
    let size = libc::c_int::try_from(SOCKET_RECORD_SIZE).expect("792 fits an int");
    let read =
        unsafe { libc::proc_pidfdinfo(pid, fd, FD_SOCKET_INFO, (&raw mut record).cast(), size) };
    if read == size {
        return Ok(Some(record));
    }
    if read > 0 {
        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::EBADF | libc::ENOTSOCK | libc::ESRCH) => Ok(None),
        _ => Err(error),
    }
}

/// One descriptor's TCP listener. Two are equal only for the same socket, seen under the same
/// descriptor number at the same local address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listener {
    pub fd: i32,
    pub address: std::net::IpAddr,
    identity: [u64; 3],
}

/// Reads one descriptor of one process, and no other, as a TCP listener on `port`. Inputs: the
/// process, the descriptor and the port. Output: the listener; none when the descriptor is
/// closed, holds anything else or the process ended; `InvalidData` for a listener with no
/// address family; else the system error, which says nothing about the socket.
pub fn tcp_listener(pid: i32, fd: i32, port: u16) -> std::io::Result<Option<Listener>> {
    assert!(pid > 0 && port != 0);
    let Some(record) = socket_record(pid, fd)? else {
        return Ok(None);
    };
    let identity = record.identity();
    let address = record.listening_on(port)?;
    Ok(address.map(|address| Listener {
        fd,
        address,
        identity,
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        AT_ADDRESS_V4, AT_ADDRESS_V6, AT_BLOCK, AT_FLAGS, AT_GENERATION, AT_KIND, AT_LOCAL_PORT,
        AT_SOCKET, AT_STATE, FD_SOCKET_INFO, INI_IPV4, INI_IPV6, KIND_TCP, SOCKET_RECORD_SIZE,
        STATE_LISTEN, SocketRecord, socket_descriptors, tcp_listener,
    };
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::os::fd::AsRawFd;

    const PROBE: &str = r#"#include <libproc.h>
#include <stddef.h>
#include <stdio.h>
#include <sys/proc_info.h>
int main(void) {
    printf("size %zu\n", sizeof(struct socket_fdinfo));
    printf("align %zu\n", _Alignof(struct socket_fdinfo));
    printf("kind %zu\n", offsetof(struct socket_fdinfo, psi.soi_kind));
    printf("socket %zu\n", offsetof(struct socket_fdinfo, psi.soi_so));
    printf("block %zu\n", offsetof(struct socket_fdinfo, psi.soi_pcb));
    printf("generation %zu\n", offsetof(struct socket_fdinfo, psi.soi_proto.pri_tcp.tcpsi_ini.insi_gencnt));
    printf("local_port %zu\n", offsetof(struct socket_fdinfo, psi.soi_proto.pri_tcp.tcpsi_ini.insi_lport));
    printf("flags %zu\n", offsetof(struct socket_fdinfo, psi.soi_proto.pri_tcp.tcpsi_ini.insi_vflag));
    printf("address_v6 %zu\n", offsetof(struct socket_fdinfo, psi.soi_proto.pri_tcp.tcpsi_ini.insi_laddr.ina_6));
    printf("address_v4 %zu\n", offsetof(struct socket_fdinfo, psi.soi_proto.pri_tcp.tcpsi_ini.insi_laddr.ina_46.i46a_addr4));
    printf("state %zu\n", offsetof(struct socket_fdinfo, psi.soi_proto.pri_tcp.tcpsi_state));
    printf("sizes %zu %zu %zu %zu\n", sizeof(((struct socket_info *)0)->soi_kind), sizeof(((struct in_sockinfo *)0)->insi_lport), sizeof(((struct in_sockinfo *)0)->insi_vflag), sizeof(((struct tcp_sockinfo *)0)->tcpsi_state));
    printf("fd_socket_info %d\n", PROC_PIDFDSOCKETINFO);
    printf("kind_tcp %d\n", SOCKINFO_TCP);
    printf("state_listen %d\n", TSI_S_LISTEN);
    printf("ini_ipv4 %d\n", INI_IPV4);
    printf("ini_ipv6 %d\n", INI_IPV6);
    printf("fd_list %d %d %zu\n", PROC_PIDLISTFDS, PROX_FDTYPE_SOCKET, sizeof(struct proc_fdinfo));
    return 0;
}
"#;

    /// A record of a TCP socket in `state` on `port` with the address flags and one local
    /// address, written where its family sits: the IPv4 bytes are the last four of the IPv6
    /// ones, as in the kernel's union. Inputs: the state, port, flags and address. Output: the
    /// record.
    fn record(state: i32, port: u16, flags: u8, address: IpAddr) -> SocketRecord {
        let mut record = SocketRecord([0; SOCKET_RECORD_SIZE]);
        record.0[AT_KIND..AT_KIND + 4].copy_from_slice(&KIND_TCP.to_ne_bytes());
        record.0[AT_STATE..AT_STATE + 4].copy_from_slice(&state.to_ne_bytes());
        record.0[AT_LOCAL_PORT..AT_LOCAL_PORT + 4]
            .copy_from_slice(&i32::from(port.to_be()).to_ne_bytes());
        record.0[AT_FLAGS] = flags;
        match address {
            IpAddr::V4(v4) => {
                record.0[AT_ADDRESS_V4..AT_ADDRESS_V4 + 4].copy_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                record.0[AT_ADDRESS_V6..AT_ADDRESS_V6 + 16].copy_from_slice(&v6.octets());
            }
        }
        record
    }

    /// Every size, offset and constant the check reads equals the SDK header's: a C probe is
    /// built with `xcrun clang` against the SDK and run, and its lines must equal this
    /// crate's, so an SDK that moves a field fails here and never reads a wrong one.
    #[test]
    fn the_socket_record_layout_and_constants_are_the_sdk_headers() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("probe.c");
        let binary = folder.path().join("probe");
        std::fs::write(&source, PROBE).unwrap();
        let built = std::process::Command::new("/usr/bin/xcrun")
            .args(["clang", "-Wall", "-Werror", "-o"])
            .arg(&binary)
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "the probe builds against the SDK: {}",
            String::from_utf8_lossy(&built.stderr)
        );
        let ran = std::process::Command::new(&binary).output().unwrap();
        drop(folder);
        assert!(ran.status.success(), "the probe runs");
        let printed = String::from_utf8(ran.stdout).unwrap();
        let ours = [
            format!("size {SOCKET_RECORD_SIZE}"),
            format!("align {}", std::mem::align_of::<SocketRecord>()),
            format!("kind {AT_KIND}"),
            format!("socket {AT_SOCKET}"),
            format!("block {AT_BLOCK}"),
            format!("generation {AT_GENERATION}"),
            format!("local_port {AT_LOCAL_PORT}"),
            format!("flags {AT_FLAGS}"),
            format!("address_v6 {AT_ADDRESS_V6}"),
            format!("address_v4 {AT_ADDRESS_V4}"),
            format!("state {AT_STATE}"),
            "sizes 4 4 1 4".to_owned(),
            format!("fd_socket_info {FD_SOCKET_INFO}"),
            format!("kind_tcp {KIND_TCP}"),
            format!("state_listen {STATE_LISTEN}"),
            format!("ini_ipv4 {INI_IPV4}"),
            format!("ini_ipv6 {INI_IPV6}"),
            format!(
                "fd_list {} {} {}",
                libc::PROC_PIDLISTFDS,
                libc::PROX_FDTYPE_SOCKET,
                std::mem::size_of::<libc::proc_fdinfo>()
            ),
        ];
        assert_eq!(printed.lines().collect::<Vec<_>>(), ours, "{printed}");
    }

    /// A record reads as a listener only when it is TCP, in LISTEN and on the port; a socket
    /// that takes both families reads as its IPv4 address, an IPv6 one as its IPv6 address,
    /// and a listener with neither flag fails closed instead of reading as no listener.
    #[test]
    fn a_record_is_a_listener_only_in_listen_on_the_port_and_one_with_no_family_fails_closed() {
        let port = 41_234;
        let v4 = IpAddr::from(Ipv4Addr::LOCALHOST);
        let v6 = IpAddr::from(Ipv6Addr::LOCALHOST);
        let read =
            |state, flags, address, asked| record(state, port, flags, address).listening_on(asked);
        assert_eq!(read(STATE_LISTEN, INI_IPV4, v4, port).unwrap(), Some(v4));
        assert_eq!(
            read(STATE_LISTEN, INI_IPV4 | INI_IPV6, v4, port).unwrap(),
            Some(v4),
            "a socket taking both families reads as its IPv4 address"
        );
        assert_eq!(read(STATE_LISTEN, INI_IPV6, v6, port).unwrap(), Some(v6));
        assert_eq!(read(STATE_LISTEN, INI_IPV4, v4, port + 1).unwrap(), None);
        assert_eq!(
            read(STATE_LISTEN + 3, INI_IPV4, v4, port).unwrap(),
            None,
            "an established socket on the port is no listener"
        );
        let mut udp = record(STATE_LISTEN, port, INI_IPV4, v4);
        udp.0[AT_KIND..AT_KIND + 4].copy_from_slice(&1_i32.to_ne_bytes());
        assert_eq!(udp.listening_on(port).unwrap(), None);
        assert_eq!(
            read(STATE_LISTEN, 0, v4, port).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
    }

    /// This process's listeners on one port are named with their addresses, 127.0.0.1 and
    /// [::1]; the connection the first accepted on that port is not a listener; once both
    /// close, none of this process's is named.
    #[test]
    fn this_process_listeners_are_named_and_an_accepted_or_closed_socket_is_not() {
        let own = i32::try_from(std::process::id()).unwrap();
        let mine = |port: u16| {
            let mut found: Vec<IpAddr> = socket_descriptors(own)
                .unwrap()
                .into_iter()
                .filter_map(|fd| tcp_listener(own, fd, port).unwrap())
                .map(|listener| listener.address)
                .collect();
            found.sort_unstable();
            found
        };
        let (v4, v6, port) = (0..20)
            .find_map(|_| {
                let v4 = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
                let port = v4.local_addr().unwrap().port();
                let v6 = std::net::TcpListener::bind((Ipv6Addr::LOCALHOST, port)).ok()?;
                Some((v4, v6, port))
            })
            .expect("a port free on both loopbacks");
        let client = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let (accepted, _) = v4.accept().unwrap();
        assert_eq!(accepted.local_addr().unwrap().port(), port);
        assert_eq!(
            mine(port),
            vec![
                IpAddr::from(Ipv4Addr::LOCALHOST),
                IpAddr::from(Ipv6Addr::LOCALHOST)
            ]
        );
        drop((accepted, client, v4, v6));
        assert_eq!(mine(port), Vec::<IpAddr>::new());
    }

    /// One descriptor reads equal for as long as it holds the same socket, reads as another
    /// listener once a new socket takes its number on the same port, and reads as none once it
    /// is closed, holds a file or its process ended.
    #[test]
    #[allow(unsafe_code)]
    fn a_listener_is_the_same_only_while_its_descriptor_holds_the_same_socket() {
        let own = i32::try_from(std::process::id()).unwrap();
        let first = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = first.local_addr().unwrap().port();
        let fd = first.as_raw_fd();
        let seen = tcp_listener(own, fd, port).unwrap().unwrap();
        assert_eq!(tcp_listener(own, fd, port).unwrap(), Some(seen));
        let file = std::fs::File::open("/dev/null").unwrap();
        // SAFETY: both descriptors are open and owned by this test, which closes each once.
        assert_eq!(unsafe { libc::dup2(file.as_raw_fd(), fd) }, fd);
        assert_eq!(tcp_listener(own, fd, port).unwrap(), None, "a file");
        let again = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        // SAFETY: as above.
        assert_eq!(unsafe { libc::dup2(again.as_raw_fd(), fd) }, fd);
        let now = tcp_listener(own, fd, port).unwrap().unwrap();
        assert_eq!((now.fd, now.address), (seen.fd, seen.address));
        assert_ne!(now, seen, "a new socket under the same number");
        let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let ended = i32::try_from(child.id()).unwrap();
        child.wait().unwrap();
        assert_eq!(tcp_listener(ended, fd, port).unwrap(), None, "no process");
    }

    /// A process that ended and one that holds no descriptor have no socket descriptors;
    /// another user's process is an error and not an empty list.
    #[test]
    #[allow(unsafe_code)]
    fn an_empty_list_is_told_from_a_list_that_could_not_be_read() {
        let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
        let ended = i32::try_from(child.id()).unwrap();
        child.wait().unwrap();
        assert_eq!(socket_descriptors(ended).unwrap(), Vec::<i32>::new());
        let folder = tempfile::tempdir().unwrap();
        let closed = folder.path().join("closed");
        let mut bare = std::process::Command::new("/usr/bin/perl")
            .args([
                "-e",
                "close STDIN; close STDOUT; close STDERR; mkdir $ARGV[0]; sleep 60",
            ])
            .arg(&closed)
            .spawn()
            .unwrap();
        let began = std::time::Instant::now();
        while !closed.exists() && began.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let none = socket_descriptors(i32::try_from(bare.id()).unwrap());
        bare.kill().unwrap();
        bare.wait().unwrap();
        assert_eq!(none.unwrap(), Vec::<i32>::new());
        // SAFETY: geteuid takes nothing and cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            assert_eq!(
                socket_descriptors(1).unwrap_err().kind(),
                std::io::ErrorKind::PermissionDenied
            );
        }
    }
}
