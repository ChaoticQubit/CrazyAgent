use super::caller_rows::{serving, trapped};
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
