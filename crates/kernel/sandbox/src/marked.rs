//! A socket in the state another program's look can leave it in, for the rows that prove our
//! readers go on there.

use rustix::io::Errno;
use std::os::fd::{AsFd, AsRawFd, IntoRawFd, OwnedFd};
use std::time::Duration;

/// Marks the socket behind `socket` as one the kernel is closing, as any program does that reads
/// the record of a descriptor of it while its holder closes that one, then answers the error a
/// waiting read of it ends with. Input: a blocking socket with nothing to read.
pub fn mark_closing(socket: &impl AsFd) -> Option<i32> {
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
