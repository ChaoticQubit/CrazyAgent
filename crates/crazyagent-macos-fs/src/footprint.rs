/// The most processes of a group whose memory is read.
const PROCESSES_MAX: usize = 256;

/// Reads the memory the processes of a group hold together, as `footprint` counts it: what they
/// wrote, in memory or compressed, and no file they only mapped. Safety contract of its two
/// unsafe calls: the first gets a local list and exactly its size in bytes, the second a local
/// record of the layout its version names, and both locals outlive the calls. Input: the group.
/// Output: the bytes, or none when no process of it can be read.
#[allow(unsafe_code)]
#[must_use]
pub fn group_footprint(group: i32) -> Option<u64> {
    let mut pids: [libc::pid_t; PROCESSES_MAX] = [0; PROCESSES_MAX];
    let bytes = libc::c_int::try_from(std::mem::size_of_val(&pids)).ok()?;
    // SAFETY: the list is a local of exactly the size passed and outlives the call.
    let listed = unsafe { libc::proc_listpgrppids(group, pids.as_mut_ptr().cast(), bytes) };
    let listed = usize::try_from(listed).ok()?.min(PROCESSES_MAX);
    let held = |pid: &libc::pid_t| {
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: the record is a local of the layout that `RUSAGE_INFO_V4` names, it outlives the
        // call, and all zeros is a value of it, so it is whole whatever the kernel writes.
        let (failed, info) = unsafe {
            let failed =
                libc::proc_pid_rusage(*pid, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast());
            (failed, info.assume_init())
        };
        (failed == 0).then_some(info.ri_phys_footprint)
    };
    let read: Vec<u64> = pids[..listed]
        .iter()
        .filter(|pid| **pid > 0)
        .filter_map(held)
        .collect();
    (!read.is_empty()).then(|| read.iter().sum())
}

#[cfg(test)]
#[path = "footprint_tests.rs"]
mod tests;
