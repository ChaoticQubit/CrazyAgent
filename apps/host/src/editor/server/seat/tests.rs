use std::cell::RefCell;
use std::io::{self, BufRead};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

use crazyagent_macos_fs::Listener;
use rustix::process::Pid;

use super::mac::{Kernel, Reads, Seat, find_by};
use super::{Found, Holder};

/// Listens on each address given, on one port it prints, and waits.
const LISTEN: &str = r#"
use strict; use IO::Socket::IP;
my ($port, @held) = (0);
for my $address (@ARGV) {
    push @held, IO::Socket::IP->new(LocalHost => $address, LocalPort => $port, Listen => 8) || die;
    $port = $held[0]->sockport;
}
$| = 1; print "$port\n"; sleep 60;
"#;

/// A stand-in server in a group of its own.
struct Server {
    child: Child,
    port: u16,
}

impl Server {
    fn on(addresses: &[&str]) -> Self {
        let mut command = Command::new("/usr/bin/perl");
        command.args(["-e", LISTEN, "--"]).args(addresses);
        command.stdout(Stdio::piped()).process_group(0);
        let mut child = kernel_processes::spawn_gate::spawn(&mut command).unwrap();
        let mut line = String::new();
        let mut said = io::BufReader::new(child.stdout.take().unwrap());
        said.read_line(&mut line).unwrap();
        let port = line.trim_end().parse().unwrap();
        Self { child, port }
    }

    fn group(&self) -> Pid {
        Pid::from_child(&self.child)
    }

    fn pid(&self) -> i32 {
        self.group().as_raw_nonzero().get()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn bind(address: impl std::net::ToSocketAddrs) -> TcpListener {
    kernel_processes::spawn_gate::bind_tcp_std(address).unwrap()
}

/// The system's answers, with every process and record asked for written down.
#[derive(Default)]
struct Seen {
    listed: RefCell<Vec<i32>>,
    read: RefCell<Vec<(i32, i32)>>,
    fails: bool,
    closed: Option<i32>,
}

impl Reads for Seen {
    fn accepts(&self, port: u16) -> bool {
        Kernel.accepts(port)
    }

    fn processes(&self) -> io::Result<Vec<i32>> {
        Kernel.processes()
    }

    fn descriptors(&self, pid: i32) -> io::Result<Vec<i32>> {
        self.listed.borrow_mut().push(pid);
        if self.closed == Some(pid) {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Kernel.descriptors(pid)
    }

    fn listener(&self, pid: i32, fd: i32, port: u16) -> io::Result<Option<Listener>> {
        self.read.borrow_mut().push((pid, fd));
        if self.fails {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Kernel.listener(pid, fd, port)
    }
}

fn seated(seen: &Seen, server: &Server) -> Seat {
    let found = find_by(seen, server.port, server.group());
    let Found::Ours(seat) = found else {
        panic!("{found:?}");
    };
    seat
}

#[test]
fn only_the_groups_processes_are_read_and_then_only_the_one_descriptor() {
    let outside = bind((Ipv4Addr::LOCALHOST, 0));
    let server = Server::on(&["127.0.0.1"]);
    let beside = bind((Ipv6Addr::LOCALHOST, server.port));
    let seen = Seen::default();
    let seat = seated(&seen, &server);
    assert_eq!(seat.pid, server.pid());
    assert_eq!(*seen.listed.borrow(), [server.pid()]);
    assert!(
        seen.read
            .borrow()
            .iter()
            .all(|(pid, _)| *pid == server.pid())
    );
    seen.read.borrow_mut().clear();
    assert_eq!(seat.holds_by(&seen), Holder::Ours);
    assert_eq!(*seen.read.borrow(), [(server.pid(), seat.listener.fd)]);
    assert_eq!(*seen.listed.borrow(), [server.pid()]);
    drop((outside, beside));
}

#[test]
fn a_server_that_ended_is_lost_with_nothing_read() {
    let server = Server::on(&["127.0.0.1"]);
    let seat = seated(&Seen::default(), &server);
    drop(server);
    let seen = Seen::default();
    assert_eq!(seat.holds_by(&seen), Holder::Lost);
    assert!(seen.read.borrow().is_empty());
}

#[test]
fn a_record_that_cannot_be_read_is_neither_ours_nor_lost() {
    let server = Server::on(&["127.0.0.1"]);
    let seat = seated(&Seen::default(), &server);
    let failing = Seen {
        fails: true,
        ..Seen::default()
    };
    assert_eq!(seat.holds_by(&failing), Holder::Unread);
    assert_eq!(
        find_by(&failing, server.port, server.group()),
        Found::Unread
    );
}

#[test]
fn a_group_listening_beyond_the_loopback_address_is_not_ours() {
    for addresses in [&["0.0.0.0"][..], &["127.0.0.1", "::1"][..]] {
        let server = Server::on(addresses);
        let found = find_by(&Seen::default(), server.port, server.group());
        assert_eq!(found, Found::Another, "{addresses:?}");
    }
}

#[test]
fn a_port_the_group_does_not_listen_on_is_anothers_or_nobodys() {
    let server = Server::on(&["127.0.0.1"]);
    let stranger = bind((Ipv4Addr::LOCALHOST, 0));
    let port = stranger.local_addr().unwrap().port();
    let seen = Seen::default();
    assert_eq!(find_by(&seen, port, server.group()), Found::Another);
    assert_eq!(*seen.listed.borrow(), [server.pid()]);
    drop(stranger);
    let seen = Seen::default();
    assert_eq!(find_by(&seen, port, server.group()), Found::Nobody);
    assert!(seen.listed.borrow().is_empty() && seen.read.borrow().is_empty());
}

/// A member of the group that this user may not read, as another user's process is, does not
/// hide the server's listener; with no listener found the look says it could not read.
#[test]
fn a_member_this_user_may_not_read_hides_no_listener() {
    let server = Server::on(&["127.0.0.1"]);
    let mut command = Command::new("/bin/sleep");
    command.arg("60").process_group(server.pid());
    let mut member = kernel_processes::spawn_gate::spawn(&mut command).unwrap();
    let seen = Seen {
        closed: Some(i32::try_from(member.id()).unwrap()),
        ..Seen::default()
    };
    let found = find_by(&seen, server.port, server.group());
    let stranger = bind((Ipv4Addr::LOCALHOST, 0));
    let taken = find_by(&seen, stranger.local_addr().unwrap().port(), server.group());
    member.kill().unwrap();
    member.wait().unwrap();
    assert!(matches!(found, Found::Ours(_)), "{found:?}");
    assert_eq!(taken, Found::Unread);
}
