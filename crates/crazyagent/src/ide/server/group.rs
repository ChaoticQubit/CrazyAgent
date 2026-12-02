use super::{KILL_WAIT, STOP_GRACE, STOP_POLL};
use rustix::process::{Pid, Signal};
use std::process::Child;
use std::time::Instant;

/// Ends a server's process group: SIGTERM, then SIGKILL after [`STOP_GRACE`], and reaps
/// its leader. A signal is sent only while the group still exists, so a reused process id
/// is never hit. Inputs: the leader and its group.
pub(super) async fn end_group(child: &mut Child, group: Pid) {
    if group_present(group) {
        let _ = rustix::process::kill_process_group(group, Signal::TERM);
    }
    let grace = Instant::now() + STOP_GRACE;
    while !ended(child, group) && Instant::now() < grace {
        tokio::time::sleep(STOP_POLL).await;
    }
    let wait = Instant::now() + KILL_WAIT;
    while !ended(child, group) && Instant::now() < wait {
        let _ = rustix::process::kill_process_group(group, Signal::KILL);
        tokio::time::sleep(STOP_POLL).await;
    }
    if !ended(child, group) {
        eprintln!(
            "ide_server_group_lingers group={}",
            group.as_raw_nonzero().get()
        );
    }
}

fn ended(child: &mut Child, group: Pid) -> bool {
    !matches!(child.try_wait(), Ok(None)) && !group_present(group)
}

#[cfg(test)]
thread_local! {
    /// Whether every process group reads as still present on this thread, for a row whose
    /// server group must outlive the kill wait.
    pub(crate) static GROUP_LINGERS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn group_present(group: Pid) -> bool {
    #[cfg(test)]
    if GROUP_LINGERS.with(std::cell::Cell::get) {
        return true;
    }
    !matches!(
        rustix::process::test_kill_process_group(group),
        Err(rustix::io::Errno::SRCH)
    )
}
