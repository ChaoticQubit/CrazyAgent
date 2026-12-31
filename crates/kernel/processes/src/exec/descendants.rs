/// Kills each of this user's processes whose forking-parent chain reaches the leader, a
/// group member or one that moved to a group or session of its own; a process is killed
/// only while its pid still names the same unique id, so a reused pid is skipped. A
/// descendant whose middle ancestor already exited is not found. Input: the leader's unique
/// id. Output: none.
pub(super) fn end_descendants(leader: u64) {
    let Ok(pids) = crazyagent_macos_fs::all_pids() else {
        return;
    };
    let listed: Vec<(i32, crazyagent_macos_fs::ProcessIds)> = pids
        .into_iter()
        .filter_map(|pid| crazyagent_macos_fs::process_ids(pid).map(|ids| (pid, ids)))
        .collect();
    let mut lineage = std::collections::HashSet::from([leader]);
    for _ in 0..=listed.len() {
        let before = lineage.len();
        for (_, ids) in &listed {
            if lineage.contains(&ids.forked_from) {
                lineage.insert(ids.unique);
            }
        }
        if lineage.len() == before {
            break;
        }
    }
    assert!(lineage.len() <= listed.len() + 1);
    for (pid, ids) in &listed {
        if ids.unique != leader
            && lineage.contains(&ids.unique)
            && crazyagent_macos_fs::process_ids(*pid).is_some_and(|now| now.unique == ids.unique)
            && let Some(pid) = rustix::process::Pid::from_raw(*pid)
        {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
    }
}
