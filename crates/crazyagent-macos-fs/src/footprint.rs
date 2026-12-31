use std::io;

/// The room for process numbers a group's first listing gets.
const PROCESSES_FIRST: usize = 256;
/// The most processes of a group whose memory is added up; a larger group has no footprint.
const PROCESSES_MAX: usize = 1 << 16;

/// Lists every process of a group, asking again with more room while the list comes back full. The
/// system says a listing that failed as one of nothing, so the error it left is looked at.
/// Input: the group. Output: the numbers, none of them for a group without a process, or the error
/// when the listing failed or the group holds [`PROCESSES_MAX`] or more.
#[allow(unsafe_code)]
fn members(group: i32) -> io::Result<Vec<libc::pid_t>> {
    let mut room = PROCESSES_FIRST;
    loop {
        let mut pids: Vec<libc::pid_t> = vec![0; room];
        let bytes = libc::c_int::try_from(std::mem::size_of_val(pids.as_slice()))
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: `__error` gives this thread's own error number, which lives as long as the
        // thread. The list is a local of exactly the size passed and outlives the call.
        let listed = unsafe {
            *libc::__error() = 0;
            libc::proc_listpgrppids(group, pids.as_mut_ptr().cast(), bytes)
        };
        let error = io::Error::last_os_error();
        if listed < 0 || (listed == 0 && error.raw_os_error() != Some(0)) {
            return Err(error);
        }
        let listed = usize::try_from(listed).map_err(|_| io::ErrorKind::InvalidData)?;
        if listed < room {
            pids.truncate(listed);
            return Ok(pids);
        }
        if room >= PROCESSES_MAX {
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        room = (room * 4).min(PROCESSES_MAX);
    }
}

/// Reads the memory one process holds. Safety contract of its unsafe call: it gets a local record of
/// the layout its version names, which outlives the call. Input: its number. Output: the bytes, none
/// when there is no such process, or the error of a read that failed otherwise.
#[allow(unsafe_code)]
fn held(pid: libc::pid_t) -> io::Result<Option<u64>> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: the record is a local of the layout that `RUSAGE_INFO_V4` names, it outlives the
    // call, and all zeros is a value of it, so it is whole whatever the kernel writes.
    let (failed, info) = unsafe {
        let failed = libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, info.as_mut_ptr().cast());
        (failed, info.assume_init())
    };
    if failed == 0 {
        return Ok(Some(info.ri_phys_footprint));
    }
    match io::Error::last_os_error() {
        error if error.raw_os_error() == Some(libc::ESRCH) => Ok(None),
        error => Err(error),
    }
}

/// Reads the memory the processes of a group hold together, as `footprint` counts it: what they
/// wrote, in memory or compressed, and no file they only mapped. A process that ended since it
/// was listed holds nothing. A process is between two groups while it leaves one to lead its
/// own, so a group that lists none is read as the process of its number.
///
/// Input: the group. Output: the bytes, or none when neither the group nor its number has a process
/// that can be found, which also holds for a while for one that is ending and was not waited for.
///
/// # Errors
///
/// The error of the first read that failed for any other reason, so that no process counts as
/// holding nothing because it could not be read.
pub fn group_footprint(group: i32) -> io::Result<Option<u64>> {
    let mut pids = members(group)?;
    if pids.is_empty() {
        pids.push(group);
    }
    let mut sum = None;
    for pid in pids.into_iter().filter(|pid| *pid > 0) {
        if let Some(bytes) = held(pid)? {
            sum = Some(sum.unwrap_or(0_u64).saturating_add(bytes));
        }
    }
    Ok(sum)
}

#[cfg(test)]
#[path = "footprint_tests.rs"]
mod tests;
