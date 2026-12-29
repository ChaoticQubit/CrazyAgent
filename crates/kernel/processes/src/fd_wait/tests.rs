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
