/// The room for process numbers a group's first listing gets.
const PROCESSES_FIRST: usize = 256;
/// The most processes of a group whose memory is added up; a larger group has no footprint.
const PROCESSES_MAX: usize = 1 << 16;

/// Lists every process of a group, asking again with more room while the list comes back full.
/// Safety contract of its unsafe call: it gets a local list and exactly that list's size in
/// bytes. Input: the group. Output: the numbers, none of them for a group without a process, or
/// none when the listing failed or the group holds [`PROCESSES_MAX`] or more.
#[allow(unsafe_code)]
fn members(group: i32) -> Option<Vec<libc::pid_t>> {
    let mut room = PROCESSES_FIRST;
    loop {
        let mut pids: Vec<libc::pid_t> = vec![0; room];
        let bytes = libc::c_int::try_from(std::mem::size_of_val(pids.as_slice())).ok()?;
        // SAFETY: the list is a local of exactly the size passed and outlives the call.
        let listed = unsafe { libc::proc_listpgrppids(group, pids.as_mut_ptr().cast(), bytes) };
        let listed = usize::try_from(listed).ok()?;
        if listed < room {
            pids.truncate(listed);
            return Some(pids);
        }
        if room >= PROCESSES_MAX {
            return None;
        }
        room = (room * 4).min(PROCESSES_MAX);
    }
}

/// Reads the memory the processes of a group hold together, as `footprint` counts it: what they
/// wrote, in memory or compressed, and no file they only mapped. A process that ended since it
/// was listed holds nothing. A process is between two groups while it leaves one to lead its
/// own, so a group that lists none is read as the process of its number. Safety contract of its
/// unsafe call: it gets a local record of the layout its version names, which outlives the call.
/// Input: the group. Output: the bytes, or none when the group and its number have no process
/// or not every process of the group can be read.
#[allow(unsafe_code)]
#[must_use]
pub fn group_footprint(group: i32) -> Option<u64> {
    let read = |pid: libc::pid_t| {
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
        // SAFETY: the record is a local of the layout that `RUSAGE_INFO_V4` names, it outlives the
        // call, and all zeros is a value of it, so it is whole whatever the kernel writes.
        let (failed, info) = unsafe {
            let failed = libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast());
            (failed, info.assume_init())
        };
        if failed == 0 {
            Ok(info.ri_phys_footprint)
        } else {
            Err(std::io::Error::last_os_error().raw_os_error())
        }
    };
    let members = members(group)?;
    if members.is_empty() {
        return read(group).ok();
    }
    members
        .into_iter()
        .filter(|pid| *pid > 0)
        .try_fold(0_u64, |sum, pid| match read(pid) {
            Ok(held) => Some(sum.saturating_add(held)),
            Err(Some(libc::ESRCH)) => Some(sum),
            Err(_) => None,
        })
}

#[cfg(test)]
#[path = "footprint_tests.rs"]
mod tests;
