use super::{PID_UNIQUE_IDS, ProcessIds, UniqueIdsInfo};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::sync::OnceLock;

/// The `proc_pidinfo` argument that lets a lookup also find a process from the start of its exit
/// until it is reaped.
const ENDED_TOO: u64 = 1;

/// The most events one call to the kernel's queue hands over.
const EVENTS_MAX: usize = 64;

/// The words of an audit token, and which two hold the process number and its version.
const TOKEN_WORDS: usize = 8;
const TOKEN_PID: usize = 5;
const TOKEN_VERSION: usize = 7;

type SignalByToken = unsafe extern "C" fn(*mut u32, libc::c_int) -> libc::c_int;

/// What the kernel keeps of a process from its birth until it is reaped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Birth {
    pub ids: ProcessIds,
    /// Whether the process ended and waits to be reaped, so it starts nothing and holds no file any
    /// more. One in the middle of its exit has not ended: a write it began may still reach a file.
    pub ended: bool,
    version: i32,
    parent_version: i32,
}

impl Birth {
    /// Whether another process started this one, by the version the kernel gives each process and
    /// again each time it runs another program. Input: the other's birth, as read while it still
    /// had the version it started this one with. Output: the answer.
    #[must_use]
    pub fn started_by(&self, parent: &Self) -> bool {
        self.parent_version == parent.version
    }
}

/// Reads a process's [`Birth`], of one that ended and is not reaped too. Input: the process
/// number. Output: it, or none for a number no process has.
#[must_use]
pub fn birth(pid: i32) -> Option<Birth> {
    let born = |info: UniqueIdsInfo, ended| {
        Some(Birth {
            ids: info.ids()?,
            ended,
            version: info.version,
            parent_version: info.parent_version,
        })
    };
    if let Some(info) = unique_ids(pid, 0) {
        return born(info, false);
    }
    let info = unique_ids(pid, ENDED_TOO)?;
    born(info, waits_to_be_reaped(pid)?)
}

/// Whether a process finished its exit. Input: the process number. Output: the answer, or none for
/// a number no process has.
#[allow(unsafe_code)]
fn waits_to_be_reaped(pid: i32) -> Option<bool> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdshortinfo>::uninit();
    let size = libc::c_int::try_from(std::mem::size_of_val(&info)).ok()?;
    // SAFETY: `info` is a local of exactly the size passed, which outlives the call.
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDT_SHORTBSDINFO,
            ENDED_TOO,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: the kernel filled the whole value, as the size it returned says.
    (read == size).then(|| unsafe { info.assume_init() }.pbsi_status == libc::SZOMB)
}

#[allow(unsafe_code)]
fn unique_ids(pid: i32, argument: u64) -> Option<UniqueIdsInfo> {
    let mut info = UniqueIdsInfo::default();
    let size = libc::c_int::try_from(std::mem::size_of::<UniqueIdsInfo>()).ok()?;
    // SAFETY: `info` is a local of exactly the size passed, which outlives the call.
    let read =
        unsafe { libc::proc_pidinfo(pid, PID_UNIQUE_IDS, argument, (&raw mut info).cast(), size) };
    (read == size).then_some(info)
}

/// Sends a signal to the one process a [`Birth`] was read from. The kernel compares the number's
/// version, which no two processes share, so a number that names another process by now is refused.
/// A macOS without that call gets the signal by number right after its birth is read again; numbers
/// are handed out in order, so one comes back only after all the others. Inputs: the process number,
/// its birth and the signal. Output: Ok, `ESRCH` once that process ended or runs another program, or
/// the system error.
pub fn signal_born(pid: i32, born: &Birth, signal: i32) -> io::Result<()> {
    match by_token() {
        Some(call) => signal_by_token(call, pid, born.version, signal),
        None => signal_by_number(pid, born, signal),
    }
}

#[allow(unsafe_code)]
fn by_token() -> Option<SignalByToken> {
    static CALL: OnceLock<Option<SignalByToken>> = OnceLock::new();
    *CALL.get_or_init(|| {
        // SAFETY: the name is a C string and the handle stands for every loaded library.
        let found =
            unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"proc_signal_with_audittoken".as_ptr()) };
        if found.is_null() {
            return None;
        }
        // SAFETY: libproc.h declares the symbol with exactly this signature.
        Some(unsafe { std::mem::transmute::<*mut libc::c_void, SignalByToken>(found) })
    })
}

#[allow(unsafe_code)]
fn signal_by_token(call: SignalByToken, pid: i32, version: i32, signal: i32) -> io::Result<()> {
    let mut token = [0_u32; TOKEN_WORDS];
    token[TOKEN_PID] = pid.cast_unsigned();
    token[TOKEN_VERSION] = version.cast_unsigned();
    // SAFETY: `token` is a local as large as an audit token, which outlives the call.
    match unsafe { call(token.as_mut_ptr(), signal) } {
        0 => Ok(()),
        error => Err(io::Error::from_raw_os_error(error)),
    }
}

#[allow(unsafe_code)]
fn signal_by_number(pid: i32, born: &Birth, signal: i32) -> io::Result<()> {
    if birth(pid) != Some(*born) {
        return Err(io::Error::from_raw_os_error(libc::ESRCH));
    }
    // SAFETY: the call takes two numbers and no memory.
    match unsafe { libc::kill(pid, signal) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// A kernel queue that tells which of the processes it follows started another one. Its
/// descriptor reads as ready while it holds an event, and a child never inherits it.
#[derive(Debug)]
pub struct Forks(OwnedFd);

impl Forks {
    /// Makes a queue that follows nothing yet. Output: it, or the system error.
    #[allow(unsafe_code)]
    pub fn new() -> io::Result<Self> {
        // SAFETY: the call takes nothing.
        let queue = unsafe { libc::kqueue() };
        if queue < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the kernel just made this descriptor and nothing else holds it.
        Ok(Self(unsafe { OwnedFd::from_raw_fd(queue) }))
    }

    /// Follows a process until it ends, whatever program it runs later. Inputs: its number and the
    /// tag its events carry. Output: Ok, or the system error, `ESRCH` for one that ended.
    #[allow(unsafe_code)]
    pub fn follow(&self, pid: i32, tag: u64) -> io::Result<()> {
        let change = libc::kevent64_s {
            ident: u64::from(pid.cast_unsigned()),
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags: libc::NOTE_FORK | libc::NOTE_EXIT,
            data: 0,
            udata: tag,
            ext: [0; 2],
        };
        // SAFETY: the one change is a local that outlives the call, and no event is asked for.
        let taken = unsafe {
            libc::kevent64(
                self.0.as_raw_fd(),
                &raw const change,
                1,
                std::ptr::null_mut(),
                0,
                0,
                std::ptr::null(),
            )
        };
        if taken < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Takes every event the queue holds now, without waiting. Output: the tag of each process
    /// that started another one since its last event, or the system error.
    #[allow(unsafe_code)]
    pub fn taken(&self) -> io::Result<Vec<u64>> {
        let none = libc::kevent64_s {
            ident: 0,
            filter: 0,
            flags: 0,
            fflags: 0,
            data: 0,
            udata: 0,
            ext: [0; 2],
        };
        let mut events = [none; EVENTS_MAX];
        let now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let mut started = Vec::new();
        loop {
            // SAFETY: `events` holds as many events as the call is told, and it and `now` are
            // locals that outlive the call.
            let count = unsafe {
                libc::kevent64(
                    self.0.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    events.as_mut_ptr(),
                    libc::c_int::try_from(EVENTS_MAX).expect("a small count"),
                    0,
                    &raw const now,
                )
            };
            let count = usize::try_from(count).map_err(|_| io::Error::last_os_error())?;
            started.extend(
                events[..count]
                    .iter()
                    .filter(|event| event.fflags & libc::NOTE_FORK != 0)
                    .map(|event| event.udata),
            );
            if count < EVENTS_MAX {
                return Ok(started);
            }
        }
    }
}

impl AsFd for Forks {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

#[cfg(test)]
#[path = "births_tests.rs"]
mod tests;
