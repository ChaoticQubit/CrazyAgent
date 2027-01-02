use super::caller::Caller;
use super::opens::reopened;
use super::{Answer, Job, STOPPED_EXIT, Server, WORKERS, kind_of};
use crate::pins;
use crate::rules::Pending;
use crate::sys::{self, Notice};
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{FileType, Mode, OFlags};
use rustix::io::Errno;
use std::net::SocketAddr;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The most calls of one agent that wait at once, each in a thread of its own with two descriptors.
pub(super) const WAITS_MAX: usize = 200;
const _: () = assert!(2 * WAITS_MAX + 8 * WORKERS + 32 <= pins::ROOM as usize);

/// The stack of a thread that waits.
const STACK_BYTES: usize = 128 * 1024;

/// The pause between two looks at the callers that wait is this many times what the last look took,
/// so that looking takes at most a fiftieth of one processor, within these bounds.
const PAUSE_SHARE: u32 = 50;
const PAUSE_MIN: Duration = Duration::from_millis(20);
const PAUSE_MAX: Duration = Duration::from_millis(500);

/// What the kernel gives a call that a signal cut (`ERESTARTSYS`): the thread the signal waits for
/// runs its handler and gets `EINTR`, or makes the call again, as the handler was set up.
const CUT: Errno = Errno::from_raw_os_error(512);

/// A call that may wait for what another program does: an open of a pinned file, judged, with the
/// flags asked, or a connect of a copy of the caller's socket to a judged address.
pub(super) enum Work {
    Open { pin: OwnedFd, asked: OFlags },
    Connect { socket: OwnedFd, to: SocketAddr },
}

/// One call that waits: its id and caller, the thread that does it once that runs, whether a signal
/// of the caller's whole process waited at the last look, and the error it is to end with.
struct Wait {
    id: u64,
    tid: i32,
    thread: Option<i32>,
    shared: bool,
    end: Option<Errno>,
}

/// What a look at a waiting caller found.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Found {
    Gone,
    Waits(Pending),
}

impl Wait {
    /// Takes in what a look found. A caller that is gone or has a signal of its own ends the wait at
    /// once. A signal of its process ends it with `EINTR` when it still waits at the next look, since
    /// until then another thread may take it. The first end stays.
    fn look(&mut self, found: Found) {
        let end = match found {
            Found::Gone => Some(Errno::INTR),
            Found::Waits(Pending::Own) => Some(CUT),
            Found::Waits(Pending::Shared) if self.shared => Some(Errno::INTR),
            Found::Waits(_) => None,
        };
        self.shared = found == Found::Waits(Pending::Shared);
        self.end = self.end.or(end);
    }
}

/// The calls that wait, and what wakes the thread that looks at their callers when there is one.
#[derive(Default)]
pub(super) struct Waits {
    open: Mutex<Vec<Wait>>,
    more: Condvar,
}

impl Waits {
    fn open(&self) -> MutexGuard<'_, Vec<Wait>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does something with one waiting call, none when it does not wait any more.
    fn with<T>(&self, id: u64, what: impl FnOnce(&mut Wait) -> T) -> Option<T> {
        self.open().iter_mut().find(|wait| wait.id == id).map(what)
    }

    /// The id and the caller of each waiting call, once there is one.
    fn listed(&self) -> Vec<(u64, i32)> {
        let mut open = self.open();
        while open.is_empty() {
            open = self.more.wait(open).unwrap_or_else(PoisonError::into_inner);
        }
        open.iter().map(|wait| (wait.id, wait.tid)).collect()
    }
}

/// How long to pause after a look. Input: how long the look took.
fn pause(took: Duration) -> Duration {
    took.saturating_mul(PAUSE_SHARE).clamp(PAUSE_MIN, PAUSE_MAX)
}

impl Server {
    /// Does a call that may wait in a thread of its own, which answers it. Inputs: the call and what
    /// to do. Output: Ok once the thread is started, or `ENFILE` when [`WAITS_MAX`] calls wait or no
    /// thread can be started.
    pub(super) fn apart(self: &Arc<Self>, notice: Notice, work: Work) -> Result<(), Errno> {
        let mut open = self.waits.open();
        if open.len() >= WAITS_MAX {
            return Err(Errno::NFILE);
        }
        let server = Arc::clone(self);
        let waiter = move || {
            let waited = std::panic::catch_unwind(AssertUnwindSafe(|| server.wait(&notice, work)));
            if waited.is_err() {
                std::process::exit(STOPPED_EXIT);
            }
        };
        let thread = std::thread::Builder::new().stack_size(STACK_BYTES);
        thread.spawn(waiter).map_err(|_| Errno::NFILE)?;
        open.push(Wait {
            id: notice.id,
            tid: notice.tid,
            thread: None,
            shared: false,
            end: None,
        });
        self.waits.more.notify_one();
        Ok(())
    }

    /// Does a waiting call to its end and answers it, with no copy of the caller's socket left here by
    /// then. The call ends early only with the end a look at its caller found ([`Server::watch`]).
    /// Inputs: the call and what to do.
    fn wait(&self, notice: &Notice, work: Work) {
        let own = rustix::thread::gettid().as_raw_nonzero().get();
        self.waits.with(notice.id, |wait| wait.thread = Some(own));
        let done = loop {
            let done = sys::wakeable(|| match &work {
                Work::Open { pin, asked } => {
                    reopened(pin, *asked - OFlags::TRUNC, Mode::empty()).map(Some)
                }
                Work::Connect { socket, to } => rustix::net::connect(socket, to).map(|()| None),
            });
            if !matches!(done, Err(Errno::INTR)) {
                break done;
            }
            if let Some(end) = self.waits.with(notice.id, |wait| wait.end).flatten() {
                break Err(end);
            }
        };
        self.waits.open().retain(|wait| wait.id != notice.id);
        let answer = done.and_then(|file| match (file, &work) {
            (Some(file), Work::Open { pin, asked }) => self.hand_late(notice, pin, file, *asked),
            _ => Ok(Answer::Value(0)),
        });
        drop(work);
        self.tell(notice.id, answer);
    }

    /// Hands over a file whose open waited. A regular file, which waited for the lease another
    /// program holds on it, is judged again where it lies now and cut only then, while the call still
    /// waits and as the kernel cuts it, which needs the right to write and no open for writing.
    /// Inputs: the call, the pin the file was opened through, the file and the flags asked. Output:
    /// the answer, `EACCES`, or `ENOENT` for a call that waits no more.
    pub(super) fn hand_late(
        &self,
        notice: &Notice,
        pin: &OwnedFd,
        file: OwnedFd,
        asked: OFlags,
    ) -> Result<Answer, Errno> {
        let caller = Caller::of(notice.tid).ok_or(Errno::SRCH)?;
        let job = Job {
            server: self,
            notice,
            caller: &caller,
        };
        job.kept_pin(file.as_fd())?;
        let regular = kind_of(&rustix::fs::fstat(&file)?) == FileType::RegularFile;
        if regular && asked.contains(OFlags::TRUNC) {
            job.alive()?;
            drop(reopened(pin, asked | OFlags::NONBLOCK, Mode::empty())?);
        }
        job.hand(file, asked)
    }

    /// Looks at the caller of each waiting call, in turns for as long as the process lives, and wakes
    /// the thread of a call that is to end, again at each turn until it has ended. What is read of a
    /// caller counts only while its call waits, asked after the read.
    pub(super) fn watch(&self) {
        loop {
            let waits = self.waits.listed();
            let asked = Instant::now();
            for (id, tid) in waits {
                let pending = Caller::of(tid).and_then(|caller| caller.pending().ok());
                let found = match sys::still_valid(self.listener.as_fd(), id) {
                    true => Found::Waits(pending.unwrap_or(Pending::Nothing)),
                    false => Found::Gone,
                };
                self.waits.with(id, |wait| {
                    wait.look(found);
                    if let (Some(_), Some(thread)) = (wait.end, wait.thread) {
                        sys::wake(thread);
                    }
                });
            }
            std::thread::sleep(pause(asked.elapsed()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What ends a wait: a caller that is gone, a signal of its own at once, one of its process when
    /// it waits at two looks on end, and the first of these for good.
    #[test]
    fn a_wait_ends_by_what_the_looks_at_its_caller_find() {
        let [none, own, shared] =
            [Pending::Nothing, Pending::Own, Pending::Shared].map(Found::Waits);
        let rows: [(&[Found], Option<Errno>); 7] = [
            (&[none, none], None),
            (&[none, Found::Gone], Some(Errno::INTR)),
            (&[own], Some(CUT)),
            (&[shared], None),
            (&[shared, none, shared], None),
            (&[none, shared, shared], Some(Errno::INTR)),
            (&[own, Found::Gone], Some(CUT)),
        ];
        for (at, (looks, end)) in rows.into_iter().enumerate() {
            let mut wait = Wait {
                id: 1,
                tid: 1,
                thread: None,
                shared: false,
                end: None,
            };
            looks.iter().for_each(|found| wait.look(*found));
            assert_eq!(wait.end, end, "row {at}");
        }
    }

    #[test]
    fn a_look_that_takes_long_is_followed_by_a_long_pause_within_bounds() {
        let pauses =
            [0, 400, 2_000, 9_000, u64::MAX].map(|took| pause(Duration::from_micros(took)));
        assert_eq!(
            pauses.map(|pause| pause.as_millis()),
            [20, 20, 100, 450, 500]
        );
    }
}
