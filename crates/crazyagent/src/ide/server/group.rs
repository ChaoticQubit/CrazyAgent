use super::{GROUP, KILL_WAIT, Running, STOP_GRACE, STOP_POLL, Slot, failure, locked};
use crate::engine::EngineError;
use rustix::process::{Pid, Signal};
use std::fs;
use std::process::Child;
use std::time::Instant;

/// Ends a launch's process group by [`end_group`]. A group gone loses its record; a group
/// still present keeps it and joins the slot's lingering groups, dropping those since gone,
/// which every later stop rechecks. Inputs: the slot and the launch. Output: Ok, or
/// `ide_server_not_ended`.
pub(super) async fn end_launch(slot: &Slot, running: &mut Running) -> Result<(), EngineError> {
    if end_group(&mut running.child, running.group).await {
        let _ = fs::remove_file(running.folder.join(GROUP));
        return Ok(());
    }
    let mut lingers = locked(&slot.lingers);
    lingers.retain(|group| group_present(*group));
    lingers.push(running.group);
    Err(failure("ide_server_not_ended"))
}

/// Ends a server's process group: SIGTERM, then SIGKILL after [`STOP_GRACE`], and reaps
/// its leader. A signal is sent only while the group still exists, so a reused process id
/// is never hit. Inputs: the leader and its group. Output: whether the group is gone.
async fn end_group(child: &mut Child, group: Pid) -> bool {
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
    if ended(child, group) {
        return true;
    }
    eprintln!(
        "ide_server_group_lingers group={}",
        group.as_raw_nonzero().get()
    );
    false
}

fn ended(child: &mut Child, group: Pid) -> bool {
    #[cfg(test)]
    if LEADER_LINGERS.with(std::cell::Cell::get) {
        return false;
    }
    !matches!(child.try_wait(), Ok(None)) && !group_present(group)
}

#[cfg(test)]
thread_local! {
    /// Whether every process group reads as still present on this thread, for a row whose
    /// server group must outlive the kill wait.
    pub(crate) static GROUP_LINGERS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether every launch's leader reads as not yet ended on this thread, for a row whose
    /// leader must outlive the kill wait without being reaped in it.
    pub(crate) static LEADER_LINGERS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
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
