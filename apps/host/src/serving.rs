use kernel_storage::StorageError;
use kernel_storage::state_log::FenceCheck;
use rusqlite::Transaction;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use crate::sdk_storage::HostLog;

#[cfg(test)]
mod tests;

/// The refusal of a write made after the host stopped serving.
pub const STOPPED: &str = "host_fence_stopped";

/// The client every `events` row of a host write names.
const CLIENT: &str = "host";

/// Whether this host is serving, shared by what writes to its store and what waits on its
/// end: a write is fenced while the host serves and refused once it stops, and a wait ends
/// the moment the host stops. The host's single-instance lock already keeps any other
/// process from writing, so the fence proves only the in-process half.
pub struct Serving {
    on: Mutex<bool>,
    changed: Condvar,
    pastes_held: AtomicBool,
}

impl Serving {
    /// A host that is serving. Output: the flag.
    pub fn new() -> Self {
        Self {
            on: Mutex::new(true),
            changed: Condvar::new(),
            pastes_held: AtomicBool::new(false),
        }
    }

    /// Whether the host still serves. Output: the answer.
    pub fn is_on(&self) -> bool {
        *self.on.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Marks the host stopped and wakes every waiter. Safe to call more than once.
    pub fn stop(&self) {
        *self.on.lock().unwrap_or_else(PoisonError::into_inner) = false;
        self.changed.notify_all();
    }

    /// Holds or releases the calls that store a pasted secret. Input: whether to hold them.
    pub(crate) fn hold_pastes(&self, held: bool) {
        self.pastes_held.store(held, Ordering::SeqCst);
    }

    /// Whether a call that stores a pasted secret is to be refused for now.
    pub(crate) fn pastes_held(&self) -> bool {
        self.pastes_held.load(Ordering::SeqCst)
    }

    /// Waits until the time passes or the host stops, whichever is first. Input: the time.
    /// Output: whether the host still serves.
    pub fn wait(&self, every: Duration) -> bool {
        let on = self.on.lock().unwrap_or_else(PoisonError::into_inner);
        let (on, _) = self
            .changed
            .wait_timeout_while(on, every, |on| *on)
            .unwrap_or_else(PoisonError::into_inner);
        *on
    }

    /// Makes an attempt until one succeeds or the host stops, pausing between tries. Inputs:
    /// the pause, the attempt and what hears of the first failure. Output: what the attempt
    /// answered, or none once the host stopped.
    pub(crate) fn until_done<T, E>(
        &self,
        every: Duration,
        mut attempt: impl FnMut() -> Result<T, E>,
        failed: impl FnOnce(E),
    ) -> Option<T> {
        let mut failed = Some(failed);
        loop {
            match attempt() {
                Ok(done) => return Some(done),
                Err(error) => {
                    if let Some(failed) = failed.take() {
                        failed(error);
                    }
                }
            }
            if !self.wait(every) {
                return None;
            }
        }
    }
}

impl Default for Serving {
    fn default() -> Self {
        Self::new()
    }
}

/// The host's write fence: it passes while the host serves and refuses [`STOPPED`] after,
/// in the same transaction as the write. Input: the flag. Output: the hook.
pub fn fence(serving: Arc<Serving>) -> FenceCheck {
    Box::new(move |_| match serving.is_on() {
        true => Ok(()),
        false => Err(StorageError(STOPPED.to_owned())),
    })
}

/// The `events` row body of a host write, the shape a client's feed replays. Input: the
/// revision the write moved the store to. Output: the JSON text.
///
/// # Panics
///
/// When the revision is 0, since a write always moves it.
pub fn event_body(revision: u64) -> Result<String, StorageError> {
    assert!(revision > 0, "a host write moves the revision");
    Ok(format!(
        r#"{{"cursor":{revision},"request_id":"{CLIENT}-{revision}","client_id":"{CLIENT}"}}"#
    ))
}

/// The host's log over one request's transaction, fenced by the flag, writing the `events`
/// row [`event_body`] builds. Inputs: the transaction and the flag. Output: the log.
pub fn writing<'a, 'c>(tx: &'a Transaction<'c>, serving: &Arc<Serving>) -> HostLog<'a, 'c> {
    HostLog::writing(tx, fence(Arc::clone(serving)), event_body)
}
