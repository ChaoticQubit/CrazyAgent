use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use sdk::Refusal;
use sdk::process::{self, InstallRecipe, InstallResult};

use super::InstallCaps;

/// An install call that arrived while the host was stopping.
pub(crate) const INSTALL_HOST_STOPPING: &str = "install_host_stopping";

/// How long a count waits for the gate, far above the time a count in or out holds it.
const GATE_WAIT: Duration = Duration::from_millis(200);

const LOCK_STEP: Duration = Duration::from_millis(5);

/// Takes a lock another thread may hold for long. Inputs: the lock and the longest wait.
/// Output: the guard, or none when it was not free in time.
pub(crate) fn lock_within<T>(lock: &Mutex<T>, wait: Duration) -> Option<MutexGuard<'_, T>> {
    let since = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) if since.elapsed() >= wait => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(LOCK_STEP),
        }
    }
}

/// The refusal of work that arrived while the host was stopping.
pub(crate) const HOST_STOPPING: &str = "host_stopping";

/// The refusal of a host stop that could not be decided in time. Nothing was ended for it.
pub(crate) const STOP_LAPSED: &str = "host_stop_lapsed";

/// A kind of work the host counts while it runs, since a stop of the host cuts it off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Task {
    Installs,
    Clones,
    Pushes,
    Copies,
    Moves,
    Landings,
    Resets,
}

impl Task {
    /// The word a client reads the kind by.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Installs => "installs",
            Self::Clones => "clones",
            Self::Pushes => "pushes",
            Self::Copies => "copies",
            Self::Moves => "moves",
            Self::Landings => "landings",
            Self::Resets => "resets",
        }
    }
}

#[derive(Default)]
struct Gate {
    running: BTreeMap<Task, usize>,
    closing: bool,
}

/// The counted work running now, and whether the host is stopping.
#[derive(Default)]
pub struct Installs(Mutex<Gate>);

/// One running piece of work, counted until it is dropped.
pub(crate) struct Running<'a>(&'a Installs, Task);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let mut gate = self.0.gate();
        let left = gate.running.get_mut(&self.1).expect("counted in");
        *left -= 1;
        if *left == 0 {
            gate.running.remove(&self.1);
        }
    }
}

impl Installs {
    fn gate(&self) -> MutexGuard<'_, Gate> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts one piece of work in. Input: its kind. Output: its count, or none once the host
    /// is stopping.
    pub(crate) fn begin(&self, task: Task) -> Option<Running<'_>> {
        let mut gate = self.gate();
        if gate.closing {
            return None;
        }
        *gate.running.entry(task).or_default() += 1;
        Some(Running(self, task))
    }

    /// How many pieces of counted work run now.
    pub(crate) fn running(&self) -> usize {
        self.gate().running.values().sum()
    }

    /// The counted work by kind, without waiting for a stop that is being decided. Output:
    /// none while one is.
    pub(crate) fn by_kind(&self) -> Option<Vec<(Task, usize)>> {
        let gate = lock_within(&self.0, GATE_WAIT)?;
        Some(
            gate.running
                .iter()
                .map(|(task, count)| (*task, *count))
                .collect(),
        )
    }

    /// Whether the host is stopping, so no queued install is to be taken.
    pub(crate) fn closing(&self) -> bool {
        self.gate().closing
    }

    /// Stops new counted work for the host to stop, once `rest` agrees too; none starts while
    /// it decides. Input: the check of the other kinds, given how many counted pieces run.
    ///
    /// # Errors
    ///
    /// The refusal of `rest`, with nothing changed.
    pub(crate) fn close(
        &self,
        rest: impl FnOnce(usize) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        let mut gate = self.gate();
        rest(gate.running.values().sum())?;
        gate.closing = true;
        Ok(())
    }

    /// Stops new counted work for a host that leaves whatever ending the rest answers; none
    /// starts while it ends. Input: the ending of the other kinds.
    ///
    /// # Errors
    ///
    /// The refusal of `rest`, with no new work counted in afterwards either.
    #[cfg(unix)]
    pub(crate) fn leave(&self, rest: impl FnOnce() -> Result<(), Refusal>) -> Result<(), Refusal> {
        let mut gate = self.gate();
        gate.closing = true;
        rest()
    }
}

/// The `process.install` provider of the host, counting each install it runs so a host asked
/// to stop can tell.
pub struct Counted<'a>(pub InstallCaps, pub &'a Installs);

impl process::Provide for Counted<'_> {
    fn install(
        &self,
        caller: &'static str,
        recipe: InstallRecipe,
    ) -> Result<InstallResult, Refusal> {
        let _running = self
            .1
            .begin(Task::Installs)
            .ok_or_else(|| Refusal::Failed {
                code: INSTALL_HOST_STOPPING.to_owned(),
            })?;
        self.0.install(caller, recipe)
    }
}
