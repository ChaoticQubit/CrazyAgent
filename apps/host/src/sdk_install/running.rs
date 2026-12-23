use std::sync::{Mutex, MutexGuard, PoisonError};

use sdk::Refusal;
use sdk::process::{self, InstallRecipe, InstallResult};

use super::InstallCaps;

/// An install call that arrived while the host was stopping.
pub(crate) const INSTALL_HOST_STOPPING: &str = "install_host_stopping";

#[derive(Default)]
struct Gate {
    running: usize,
    closing: bool,
}

/// The harness installs running now, and whether the host is stopping.
#[derive(Default)]
pub struct Installs(Mutex<Gate>);

/// One running install, counted until it is dropped.
pub(crate) struct Running<'a>(&'a Installs);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.gate().running -= 1;
    }
}

impl Installs {
    fn gate(&self) -> MutexGuard<'_, Gate> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts one install in. Output: its count, or none once the host is stopping.
    pub(crate) fn begin(&self) -> Option<Running<'_>> {
        let mut gate = self.gate();
        if gate.closing {
            return None;
        }
        gate.running += 1;
        Some(Running(self))
    }

    /// How many installs run now.
    pub(crate) fn running(&self) -> usize {
        self.gate().running
    }

    /// Whether the host is stopping, so no queued install is to be taken.
    pub(crate) fn closing(&self) -> bool {
        self.gate().closing
    }

    /// Stops new installs for the host to stop, once `rest` agrees too; no install starts
    /// while it decides. Inputs: whether the owner agreed to stop running work and the check
    /// of the other kinds, given how many installs run.
    ///
    /// # Errors
    ///
    /// The refusal of `rest`, with nothing changed.
    pub(crate) fn close(
        &self,
        rest: impl FnOnce(usize) -> Result<(), Refusal>,
    ) -> Result<(), Refusal> {
        let mut gate = self.gate();
        rest(gate.running)?;
        gate.closing = true;
        Ok(())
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
        let _running = self.1.begin().ok_or_else(|| Refusal::Failed {
            code: INSTALL_HOST_STOPPING.to_owned(),
        })?;
        self.0.install(caller, recipe)
    }
}
