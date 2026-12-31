use super::*;
use std::cell::Cell;

thread_local! {
    static SHORT: Cell<usize> = const { Cell::new(0) };
}

/// Whether this thread's next poll is to fail for want of memory; counts it off. Output: the
/// answer.
pub(super) fn short_of_memory() -> bool {
    let left = SHORT.get();
    SHORT.set(left.saturating_sub(1));
    left > 0
}

/// A poll the system had no memory for is asked again until the descriptor is ready, and a
/// deadline that passes meanwhile still ends the wait.
#[test]
fn a_poll_short_of_memory_is_asked_again() {
    let (rouse, woken) = wake_pair().unwrap();
    rouse.rouse();
    SHORT.set(3);
    let mut fds = [PollFd::new(&woken, PollFlags::IN)];
    assert_eq!(ready(&mut fds, None).unwrap(), 1);
    assert_eq!(SHORT.get(), 0);
    SHORT.set(usize::MAX);
    let start = Instant::now();
    let until = start + Duration::from_millis(50);
    assert_eq!(ready(&mut fds, Some(until)).unwrap(), 0);
    assert!(start.elapsed() >= Duration::from_millis(50));
    SHORT.set(0);
}

/// Marks the socket behind `socket` as one the kernel is closing, as any program does that reads
/// the record of a descriptor of it while its holder closes that one, then answers the error a
/// waiting read of it ends with. Input: a blocking socket with nothing to read.
#[cfg(target_os = "macos")]
fn mark_closing(socket: &impl std::os::fd::AsFd) -> Option<i32> {
    use std::os::fd::{AsRawFd, IntoRawFd, OwnedFd};

    let copy = || -> OwnedFd { socket.as_fd().try_clone_to_owned().expect("a descriptor") };
    let (said, heard) = std::sync::mpsc::channel();
    for _ in 0..50 {
        let (closed, asked, said) = (copy(), copy(), said.clone());
        let number = closed.as_raw_fd();
        std::thread::spawn(move || {
            assert!(rustix::io::read(&closed, &mut [0_u8; 1]).is_err());
            let _ = closed.into_raw_fd();
            let after = rustix::io::read(&asked, &mut [0_u8; 1]).err();
            let _ = said.send(after.map(Errno::raw_os_error));
        });
        let early = heard.recv_timeout(Duration::from_millis(50));
        nix::unistd::close(number).expect("the descriptor is open");
        if let Ok(error) = early.or_else(|_| heard.recv_timeout(Duration::from_millis(200))) {
            return error;
        }
    }
    None
}

/// Waits a while on `far`, which hears nothing and no close: the other end is by then inside
/// its own wait. Input: a socket nothing is due on.
#[cfg(target_os = "macos")]
fn quiet(mut far: &std::os::unix::net::UnixStream) {
    use std::io::Read;
    far.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let heard = far.read(&mut [0_u8; 1]).map_err(|error| error.kind());
    assert_eq!(heard, Err(std::io::ErrorKind::WouldBlock));
    far.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
}

/// On a socket macOS marked as closing, a read that waits and a write larger than the buffer
/// still go through.
#[cfg(target_os = "macos")]
#[test]
fn a_marked_socket_is_still_read_and_written_past_every_wait() {
    use std::io::{Read, Write};

    let (held, mut peer) = crate::spawn_gate::unix_pair_std().unwrap();
    assert_eq!(mark_closing(&held), Some(Errno::BADF.raw_os_error()));
    let mut unwaited = Unwaited::new(&held, Duration::from_secs(10)).unwrap();
    let large = vec![7_u8; 1 << 20];
    let other = std::thread::spawn(move || {
        quiet(&peer);
        peer.write_all(b"g").unwrap();
        let mut heard = vec![0_u8; 1 << 20];
        peer.read_exact(&mut heard).unwrap();
        (peer, heard)
    });
    let mut byte = [0_u8; 1];
    unwaited.read_exact(&mut byte).unwrap();
    assert_eq!(&byte, b"g");
    unwaited.write_all(&large).unwrap();
    let (_peer, heard) = other.join().unwrap();
    assert_eq!(heard, large);
}

#[test]
fn a_socket_with_nothing_to_read_times_out_at_the_limit() {
    use std::io::Read;

    let (held, _peer) = crate::spawn_gate::unix_pair_std().unwrap();
    let start = Instant::now();
    let mut unwaited = Unwaited::new(&held, Duration::from_millis(50)).unwrap();
    let ended = unwaited.read(&mut [0_u8; 1]).unwrap_err();
    assert_eq!(ended.kind(), io::ErrorKind::TimedOut);
    assert!(start.elapsed() >= Duration::from_millis(50));
}
