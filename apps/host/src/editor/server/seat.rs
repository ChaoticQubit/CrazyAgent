//! Which socket a server listens on, found once and then asked about by itself.

#[cfg(not(target_os = "macos"))]
use rustix::process::Pid;

/// What a look for the server's listener found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) enum Found {
    Ours(Seat),
    /// Someone else has the port, or the server listens beyond 127.0.0.1.
    Another,
    Nobody,
    /// A list or a record could not be read, which says nothing about the port.
    Unread,
}

/// Whether the server still has its listener.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) enum Holder {
    Ours,
    Lost,
    /// The record could not be read, which says nothing about the listener.
    Unread,
}

#[cfg(target_os = "macos")]
pub(super) use mac::{Seat, find};

#[cfg(target_os = "macos")]
mod mac {
    use std::io;
    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::Duration;

    use crazyagent_macos_fs::Listener;
    use rustix::process::Pid;

    use super::{Found, Holder};

    /// How long a look waits for the port to take a connection.
    const CONNECT: Duration = Duration::from_secs(1);

    /// What a look asks the system.
    pub(super) trait Reads {
        /// Whether 127.0.0.1 takes a connection on `port`. No byte is sent.
        fn accepts(&self, port: u16) -> bool;
        /// Every process id.
        fn processes(&self) -> io::Result<Vec<i32>>;
        /// One process's socket descriptors, with no socket read.
        fn descriptors(&self, pid: i32) -> io::Result<Vec<i32>>;
        /// One descriptor's socket record, read as a listener on `port`.
        fn listener(&self, pid: i32, fd: i32, port: u16) -> io::Result<Option<Listener>>;
    }

    pub(super) struct Kernel;

    impl Reads for Kernel {
        fn accepts(&self, port: u16) -> bool {
            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
            kernel_processes::spawn_gate::connect_tcp_std_timeout(&address, CONNECT).is_ok()
        }

        fn processes(&self) -> io::Result<Vec<i32>> {
            crazyagent_macos_fs::all_pids()
        }

        fn descriptors(&self, pid: i32) -> io::Result<Vec<i32>> {
            crazyagent_macos_fs::socket_descriptors(pid)
        }

        fn listener(&self, pid: i32, fd: i32, port: u16) -> io::Result<Option<Listener>> {
            crazyagent_macos_fs::tcp_listener(pid, fd, port)
        }
    }

    fn member(pid: i32, group: Pid) -> bool {
        Pid::from_raw(pid).is_some_and(|pid| rustix::process::getpgid(Some(pid)) == Ok(group))
    }

    fn unique(pid: i32) -> Option<u64> {
        crazyagent_macos_fs::process_ids(pid).map(|ids| ids.unique)
    }

    /// The server's listener: its process, that process's own id and the socket under one of
    /// its descriptors.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(in super::super) struct Seat {
        port: u16,
        group: Pid,
        pub(super) pid: i32,
        unique: u64,
        pub(super) listener: Listener,
    }

    impl Seat {
        /// Reads the seat's one descriptor again, and no other. Output: ours only for the
        /// same socket, still listening, in the same process of the same group.
        pub(in super::super) fn holds(&self) -> Holder {
            self.holds_by(&Kernel)
        }

        pub(super) fn holds_by(&self, reads: &dyn Reads) -> Holder {
            if !member(self.pid, self.group) || unique(self.pid) != Some(self.unique) {
                return Holder::Lost;
            }
            match reads.listener(self.pid, self.listener.fd, self.port) {
                Ok(Some(now)) if now == self.listener => Holder::Ours,
                Ok(_) => Holder::Lost,
                Err(_) => Holder::Unread,
            }
        }
    }

    /// Finds the listener on `port` in the server's group, the leader first, reading no socket
    /// of another process and none until the port takes a connection. A process outside the group
    /// that was handed the server's own listening socket is not noticed. Inputs: the port, the
    /// group. Output: the seat when every listener the group has there is on 127.0.0.1;
    /// `Another` when one is not, or when the port takes connections and the group has none.
    pub(in super::super) fn find(port: u16, group: Pid) -> Found {
        find_by(&Kernel, port, group)
    }

    pub(super) fn find_by(reads: &dyn Reads, port: u16, group: Pid) -> Found {
        assert_ne!(port, 0);
        if !reads.accepts(port) {
            return Found::Nobody;
        }
        let Ok(mut pids) = reads.processes() else {
            return Found::Unread;
        };
        pids.sort_by_key(|pid| *pid != group.as_raw_nonzero().get());
        let mut seat = None;
        let mut unread = false;
        for pid in pids {
            if !member(pid, group) {
                continue;
            }
            let Some(unique) = unique(pid) else {
                continue;
            };
            let descriptors = match reads.descriptors(pid) {
                Ok(descriptors) => descriptors,
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                    unread = true;
                    continue;
                }
                Err(_) => return Found::Unread,
            };
            for fd in descriptors {
                match reads.listener(pid, fd, port) {
                    Ok(Some(listener)) if listener.address == Ipv4Addr::LOCALHOST => {
                        seat.get_or_insert(Seat {
                            port,
                            group,
                            pid,
                            unique,
                            listener,
                        });
                    }
                    Ok(Some(_)) => return Found::Another,
                    Ok(None) => {}
                    Err(_) => unread = true,
                }
            }
        }
        match seat {
            Some(seat) => Found::Ours(seat),
            None if unread => Found::Unread,
            None if reads.accepts(port) => Found::Another,
            None => Found::Nobody,
        }
    }
}

/// No system but macOS can say which process listens, so no server is taken for ours.
#[cfg(not(target_os = "macos"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Seat;

#[cfg(not(target_os = "macos"))]
impl Seat {
    pub(super) fn holds(&self) -> Holder {
        Holder::Lost
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn find(_port: u16, _group: Pid) -> Found {
    Found::Another
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
