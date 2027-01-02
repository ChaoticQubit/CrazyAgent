use super::caller_rows::{asking, refused, serving, trapped};
use super::deep_rows::Deep;
use super::waits::WAITS_MAX;
use super::*;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

/// More connects at once than a supervisor has workers.
const CONNECTS: usize = WORKERS + 1;
const _: () = assert!(CONNECTS < WAITS_MAX);

/// How long the other side answers no connect when none of them lets the next one be served.
const HUNG: Duration = Duration::from_secs(20);

/// Connects to a side that answers none yet hold no worker: a later call is answered beside them, and
/// each of them is made once the other side takes it.
#[test]
fn connects_that_wait_for_the_other_side_hold_up_no_other_call() {
    use rustix::net::{AddressFamily, SocketType, bind, getsockname, listen, socket};

    sys::take_wakes().unwrap();
    sys::hold_wakes();
    let full = socket(AddressFamily::INET, SocketType::STREAM, None).unwrap();
    bind(&full, &SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
    listen(&full, 0).unwrap();
    let to = SocketAddr::try_from(getsockname(&full).unwrap()).unwrap();
    let _fills = TcpStream::connect(to).unwrap();
    let config = Supervised {
        reach: Some(Reach {
            any: Vec::new(),
            loopback: vec![to.port()],
        }),
        ..Supervised::default()
    };
    let guards = config.guards();
    let ((give, take), (start, started)) = (channel(), channel::<()>());
    let calls = std::thread::spawn(move || {
        give.send(trapped(guards)).unwrap();
        let connects = [(); CONNECTS].map(|()| std::thread::spawn(move || TcpStream::connect(to)));
        started.recv().unwrap();
        let refused = TcpStream::connect((Ipv4Addr::LOCALHOST, to.port() ^ 1));
        let connects = connects.map(|connect| connect.join().unwrap().map(drop));
        (refused.map(drop), connects)
    });
    let server = serving(take.recv().unwrap(), config);
    let looks = Arc::clone(&server);
    std::thread::spawn(move || looks.watch());
    let (answer, answers) = channel::<()>();
    std::thread::spawn(move || {
        answers.recv_timeout(HUNG).ok();
        listen(&full, 128).unwrap();
        let taken: Vec<_> = (0..=CONNECTS)
            .map(|_| rustix::net::accept(&full).unwrap())
            .collect();
        answers.recv().ok();
        drop(taken);
    });
    let serve = || server.serve_one(sys::receive(server.listener.as_fd()).unwrap());
    let asked = Instant::now();
    (0..CONNECTS).for_each(|_| serve());
    start.send(()).unwrap();
    serve();
    let served = asked.elapsed();
    assert!(served < HUNG / 2, "the calls were served after {served:?}");
    answer.send(()).unwrap();
    let (refused, connects) = calls.join().unwrap();
    let refused = refused.unwrap_err().raw_os_error();
    assert_eq!(refused, Some(Errno::ACCESS.raw_os_error()));
    for connect in connects {
        connect.unwrap();
    }
}

/// The supervisor holds no copy of a caller's socket any more once it answers a connect, so the
/// caller has its port free by closing the socket.
#[test]
fn a_socket_is_the_callers_alone_once_its_connect_is_answered() {
    use rustix::net::{AddressFamily, SocketType, bind, connect, getsockname, socket, sockopt};

    let other = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let to = other.local_addr().unwrap();
    let config = Supervised {
        reach: Some(Reach {
            any: Vec::new(),
            loopback: vec![to.port()],
        }),
        ..Supervised::default()
    };
    let guards = config.guards();
    let (give, take) = channel();
    let calls = std::thread::spawn(move || {
        give.send(trapped(guards)).unwrap();
        let stream = || socket(AddressFamily::INET, SocketType::STREAM, None).unwrap();
        let first = stream();
        bind(&first, &SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let own = SocketAddr::try_from(getsockname(&first).unwrap()).unwrap();
        sockopt::set_socket_linger(&first, Some(Duration::ZERO)).unwrap();
        let connected = connect(&first, &to);
        drop(first);
        (connected, bind(stream(), &own))
    });
    let server = serving(take.recv().unwrap(), config);
    server.serve_one(sys::receive(server.listener.as_fd()).unwrap());
    assert_eq!(calls.join().unwrap(), (Ok(()), Ok(())));
}

/// Devices any user may open, one of which each computer these rows run on has.
const DEVICES: [&str; 3] = ["/dev/fuse", "/dev/net/tun", "/dev/vsock"];

/// Under the guard over new entries alone, an open that is to follow no link opens a device, which it
/// waits for, and a file of procfs, each with the flags asked, and is refused a link of procfs.
#[test]
fn an_open_that_follows_no_link_opens_a_device_and_a_file_of_procfs() {
    let asked = OFlags::CREATE | OFlags::NOFOLLOW;
    let open = move |path: &str| rustix::fs::openat(CWD, path, asked, Mode::empty());
    let flags = |file: OwnedFd| rustix::fs::fcntl_getfl(file).unwrap() - OFlags::NOFOLLOW;
    let device = DEVICES.into_iter().find(|path| open(path).is_ok());
    let device = device.expect("a device any user may open");
    let paths = [device, "/proc/self/comm", "/proc/self/exe"];
    let expected = paths.map(|path| open(path).map(flags));
    assert_eq!(expected[2], Err(Errno::LOOP));
    let config = Supervised {
        git: Some(GitOwn::default()),
        ..Supervised::default()
    };
    let guards = config.guards();
    let (give, take) = channel();
    let calls = std::thread::spawn(move || {
        give.send(trapped(guards)).unwrap();
        paths.map(open)
    });
    let server = serving(take.recv().unwrap(), config);
    for _ in paths {
        server.serve_one(sys::receive(server.listener.as_fd()).unwrap());
    }
    assert_eq!(calls.join().unwrap().map(|file| file.map(flags)), expected);
}

/// A file whose open waited is not cut for a caller whose call has ended by then.
#[test]
fn a_file_is_not_cut_for_a_call_that_waits_no_more() {
    let deep = Deep::new("cut", 0);
    let path = deep.top.join("file");
    std::fs::write(&path, "kept").unwrap();
    let open = |flags| rustix::fs::openat(CWD, &path, flags, Mode::empty()).unwrap();
    let (server, notice, thread) = asking(&deep.last);
    refused(&server, &notice, thread);
    let asked = OFlags::WRONLY | OFlags::TRUNC;
    let handed = server.hand_late(&notice, &open(OFlags::PATH), open(OFlags::WRONLY), asked);
    assert!(matches!(handed, Err(Errno::NOENT)));
    assert_eq!(std::fs::read(&path).unwrap(), b"kept");
}
