//! One terminal's input, held by whoever writes to it, so that a message and the owner's
//! keys never mix.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use kernel_processes::exec::RunId;

/// What the owner is known to have typed into one terminal since this host started.
#[derive(Default)]
pub(super) struct Typed(Option<(RunId, Instant)>);

impl Typed {
    /// Notes that something of the owner's may be in a run's input. Inputs: the run and the
    /// time.
    pub(super) fn owner(&mut self, run: RunId, now: Instant) {
        self.0 = Some((run, now));
    }

    /// How long ago the owner last typed into this run. Output: none if never.
    pub(super) fn since(&self, run: RunId, now: Instant) -> Option<Duration> {
        let (held, at) = self.0?;
        (held == run).then(|| now.saturating_duration_since(at))
    }
}

/// The gates of the terminals, one for each name. A name nothing was typed under and nothing
/// holds is forgotten.
#[derive(Default)]
pub(super) struct Gates(Mutex<BTreeMap<String, Arc<Mutex<Typed>>>>);

/// The hold on a gate, which a writer that fell leaves usable.
pub(super) fn hold(gate: &Mutex<Typed>) -> MutexGuard<'_, Typed> {
    gate.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Gates {
    /// The gate of a terminal. Input: its name. Take it before the agents are held, never
    /// while they are.
    pub(super) fn of(&self, id: &str) -> Arc<Mutex<Typed>> {
        let mut gates = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        gates.retain(|_, gate| {
            Arc::strong_count(gate) > 1 || gate.try_lock().is_ok_and(|typed| typed.0.is_some())
        });
        Arc::clone(gates.entry(id.to_owned()).or_default())
    }
}
