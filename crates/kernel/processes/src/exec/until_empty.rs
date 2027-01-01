use super::{Run, locked};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

/// How long a run whose job is not empty is left before it is looked at again.
const LOOK_AGAIN: Duration = Duration::from_millis(100);

/// How long a run whose first process ended may have others left before that is told.
#[cfg(windows)]
pub(super) const TELL_AFTER: Duration = Duration::from_secs(30);

/// Asks whether a run's job is empty until it is, or until its table ends the run, and tells once that
/// it takes long. Inputs: the run, after how long to tell it and how, and the question, which also ends
/// what is left.
pub(super) fn until_empty(
    run: &Run,
    (after, tell): (Duration, impl FnOnce()),
    mut empty: impl FnMut() -> bool,
) {
    let began = Instant::now();
    let mut tell = Some(tell);
    while !empty() {
        if began.elapsed() >= after
            && let Some(tell) = tell.take()
        {
            tell();
        }
        let (output, _) = run
            .drained
            .wait_timeout_while(locked(&run.output), LOOK_AGAIN, |output| !output.closed)
            .unwrap_or_else(PoisonError::into_inner);
        if output.closed {
            return;
        }
    }
}

/// Tells on stderr that a run goes on though its first process ended long ago. Input: the number of
/// that process.
#[cfg(windows)]
pub(super) fn tell(pid: u32) {
    eprintln!(
        "exec_run_goes_on pid={pid}: it ended, and {} s later Windows does not say that the processes \
         it started have; the run reads as going on until they have or it is stopped",
        TELL_AFTER.as_secs()
    );
}
