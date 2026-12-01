use super::*;

/// Ends a launch: the proxy, its built-in extension's capability, the process group, its
/// token and group record, and the temp folder a confined start recorded. A Full access
/// launch's lineage takes its stop read before the group ends and settles after, off the
/// async runtime; what still runs then is named in the slot's [`Slot::left`], and a clean
/// end clears it. Inputs: the slot and its launch.
pub(super) async fn finish(slot: &Slot, mut running: Running) {
    running.proxy.abort();
    let _ = running.grants.revoke(&running.project);
    let _ = (&mut running.proxy).await;
    let lineage = match running.followed.take() {
        Some(followed) => Some(
            tokio::task::spawn_blocking(move || followed.before_stop())
                .await
                .unwrap_or(Err(Unstopped::Uncertain)),
        ),
        None => None,
    };
    end_group(&mut running.child, running.group).await;
    let _ = token::remove(&running.folder);
    let _ = fs::remove_file(running.folder.join(GROUP));
    let folder = running.folder.clone();
    let _ = tokio::task::spawn_blocking(move || remove_recorded_tmp(&folder)).await;
    if let Some(lineage) = lineage {
        let settled = tokio::task::spawn_blocking(move || lineage.and_then(Lineage::settle))
            .await
            .unwrap_or(Err(Unstopped::Uncertain));
        *locked(&slot.left) = left_names(settled);
    }
}

/// Ends a server's process group: SIGTERM, then SIGKILL after [`STOP_GRACE`], and reaps
/// its leader. A signal is sent only while the group still exists, so a reused process id
/// is never hit. Inputs: the leader and its group.
async fn end_group(child: &mut Child, group: Pid) {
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

pub(super) fn group_present(group: Pid) -> bool {
    !matches!(
        rustix::process::test_kill_process_group(group),
        Err(rustix::io::Errno::SRCH)
    )
}

/// Ends one launch of a slot's server when it is still the running one. Inputs: the slot
/// and the launch.
pub(super) async fn stop_launch(slot: &Slot, launch: u64) {
    let running = locked(&slot.state).take_if(|running| running.launch == launch);
    if let Some(running) = running {
        finish(slot, running).await;
    }
}
