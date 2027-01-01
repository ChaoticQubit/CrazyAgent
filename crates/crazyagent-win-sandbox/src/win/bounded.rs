use super::last_error;
use super::private::code;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_OPERATION_ABORTED, ERROR_SHARING_VIOLATION};
use windows_sys::Win32::System::IO::CancelSynchronousIo;
use windows_sys::Win32::System::Threading::{GetCurrentThreadId, OpenThread, THREAD_TERMINATE};

/// How long one call waits for a program that holds a lock on a file to answer that it gives it
/// back. Windows itself waits without end.
pub(super) const ANSWER_WAIT: Duration = Duration::from_millis(500);

/// How long it is between two looks at the calls that wait.
pub(super) const BETWEEN: Duration = Duration::from_millis(20);

/// The calls that run now, each with the thread it runs on and when it is over.
struct Calls {
    running: BTreeMap<u64, (Arc<OwnedHandle>, Instant)>,
    next: u64,
    watched: bool,
    /// Whether the watch waits until it is told of a call.
    asleep: bool,
}

static CALLS: Mutex<Calls> = Mutex::new(Calls {
    running: BTreeMap::new(),
    next: 0,
    watched: false,
    asleep: false,
});
static BEGUN: Condvar = Condvar::new();

thread_local! {
    static WAITED: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    static THIS_THREAD: RefCell<Option<Arc<OwnedHandle>>> = const { RefCell::new(None) };
}

/// How long this thread has waited in all for programs that hold a lock on a file.
pub(super) fn waited() -> Duration {
    WAITED.get()
}

/// Counts a wait for [`waited`].
pub(super) fn waits(time: Duration) {
    WAITED.set(WAITED.get().saturating_add(time));
}

fn calls() -> MutexGuard<'static, Calls> {
    CALLS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs one call of Windows on a file and ends it when it still waits after [`ANSWER_WAIT`] for
/// another program to give back a lock on the file. Windows keeps an operation that waits so in a
/// state it can be canceled in, and a canceled one has changed nothing. The answer is always the
/// call's own, so one that was done just before it would have been ended counts as done. Input:
/// the call, which does nothing else that waits. Output: what it gave, or a sharing violation
/// when it was ended.
pub fn bounded<T>(call: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let running = Running::begin()?;
    let done = call();
    drop(running);
    done.map_err(|error| {
        if error.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32) {
            waits(ANSWER_WAIT);
            code(ERROR_SHARING_VIOLATION)
        } else {
            error
        }
    })
}

/// One call on the list of those the watch looks at, off it when dropped. The watch ends calls
/// only while it holds the list, so none is ended after it is off.
struct Running(u64);

impl Running {
    fn begin() -> io::Result<Self> {
        let thread = this_thread()?;
        let mut calls = calls();
        if !calls.watched {
            std::thread::Builder::new()
                .name("file call watch".into())
                .spawn(watch)?;
            calls.watched = true;
        }
        let at = calls.next;
        calls.next += 1;
        let until = Instant::now() + ANSWER_WAIT;
        let before = calls.running.insert(at, (thread, until));
        assert!(before.is_none(), "each call has a number of its own");
        if calls.asleep {
            BEGUN.notify_one();
        }
        Ok(Self(at))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        calls().running.remove(&self.0);
    }
}

/// Ends each call that is over its time, for as long as the process runs. It looks again until the
/// call is off the list, since a call that does not wait yet cannot be ended yet.
fn watch() {
    let mut calls = calls();
    loop {
        if calls.running.is_empty() {
            calls.asleep = true;
            calls = BEGUN.wait(calls).unwrap_or_else(PoisonError::into_inner);
            calls.asleep = false;
        }
        while !calls.running.is_empty() {
            let now = Instant::now();
            for (thread, until) in calls.running.values() {
                if *until <= now {
                    // SAFETY: the list keeps the thread's handle open for the call, which only
                    // marks what that thread waits for.
                    unsafe { CancelSynchronousIo(thread.as_raw_handle()) };
                }
            }
            let waited = BEGUN.wait_timeout(calls, BETWEEN);
            calls = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// A handle to this thread that lets its calls be ended, opened once for each thread.
fn this_thread() -> io::Result<Arc<OwnedHandle>> {
    THIS_THREAD.with_borrow_mut(|held| {
        if let Some(thread) = held {
            return Ok(Arc::clone(thread));
        }
        // SAFETY: both calls take plain numbers, and the thread runs while it asks.
        let opened = unsafe { OpenThread(THREAD_TERMINATE, 0, GetCurrentThreadId()) };
        if opened.is_null() {
            return Err(code(last_error()));
        }
        // SAFETY: the call above gave this handle, and nothing else owns it.
        let thread = Arc::new(unsafe { OwnedHandle::from_raw_handle(opened) });
        *held = Some(Arc::clone(&thread));
        Ok(thread)
    })
}
