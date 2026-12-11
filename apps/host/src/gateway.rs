use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, OnceLock, PoisonError};

use bus_gateway::{Grants, Refusals};
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use sdk::{Capability, Refusal};

/// The most first-seen (plugin, capability) refusal pairs one run keeps for the log.
pub const REFUSALS_PENDING_MAX: usize = 1_024;

/// One queued first refusal: plugin id, capability name and the permission it needs.
pub(crate) type Queued = (&'static str, &'static str, &'static str);

/// The bundled plugins' grant table, built once from the generated `BUNDLED_GRANTS` and
/// checked against the generated `PERMISSIONS`. Output: the table.
pub fn bundled_grants() -> &'static Grants {
    static GRANTS: OnceLock<Grants> = OnceLock::new();
    GRANTS.get_or_init(|| {
        Grants::from_table(&BUNDLED_GRANTS, &PERMISSIONS).expect("the bundled grant table builds")
    })
}

/// The one process-wide refusal sink the bundled path reports to. Output: the sink.
pub fn host_refusals() -> &'static HostRefusals {
    static REFUSALS: OnceLock<HostRefusals> = OnceLock::new();
    REFUSALS.get_or_init(HostRefusals::new)
}

/// The host's refusal sink: one diagnostic line per refused call, a per-plugin count,
/// the (plugin, capability) pairs first refused in this run for a reason other than the
/// plugin being off, bounded by `REFUSALS_PENDING_MAX`, and the queue of those not yet
/// logged. A plugin the owner turned off is the owner's choice, not a permission it lacks,
/// so it is counted and never queued. Static ids only.
#[derive(Default)]
pub struct HostRefusals {
    counts: Mutex<BTreeMap<&'static str, u64>>,
    pending: Mutex<BTreeSet<(&'static str, &'static str)>>,
    queue: Mutex<Vec<Queued>>,
}

impl HostRefusals {
    /// An empty sink. Output: the sink.
    pub fn new() -> Self {
        Self {
            counts: Mutex::new(BTreeMap::new()),
            pending: Mutex::new(BTreeSet::new()),
            queue: Mutex::new(Vec::new()),
        }
    }

    /// Takes the first refusals queued since the last take. Output: them, in order.
    pub(crate) fn take_queued(&self) -> Vec<Queued> {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *queue)
    }

    /// Puts refusals whose events were not written back at the front of the queue.
    /// Input: the refusals. Output: none.
    pub(crate) fn requeue(&self, queued: Vec<Queued>) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let later = std::mem::replace(&mut *queue, queued);
        queue.extend(later);
        assert!(queue.len() <= REFUSALS_PENDING_MAX);
    }

    /// How many calls of one plugin were refused. Input: the plugin id. Output: the count.
    #[cfg(any(test, feature = "test-support"))]
    pub fn count(&self, plugin: &str) -> u64 {
        let counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        counts.get(plugin).copied().unwrap_or(0)
    }

    /// How many first-seen refusal pairs are kept. Output: the number.
    #[cfg(any(test, feature = "test-support"))]
    pub fn pending_len(&self) -> usize {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.len()
    }
}

impl Refusals for HostRefusals {
    fn refused(&self, plugin: &'static str, capability: &Capability, refusal: &Refusal) {
        let needs = match refusal {
            Refusal::NotGranted { needs, .. } => needs,
            _ => capability.needs,
        };
        let off = matches!(refusal, Refusal::PluginOff { .. });
        if off {
            eprintln!(
                "plugin_call_refused plugin={plugin} capability={} off",
                capability.name
            );
        } else {
            eprintln!(
                "plugin_call_refused plugin={plugin} capability={} needs={needs}",
                capability.name
            );
        }
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        let count = counts.entry(plugin).or_insert(0);
        *count = count.saturating_add(1);
        drop(counts);
        if off {
            return;
        }
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if pending.len() < REFUSALS_PENDING_MAX && pending.insert((plugin, capability.name)) {
            let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
            queue.push((plugin, capability.name, needs));
            assert!(queue.len() <= pending.len());
        }
        assert!(pending.len() <= REFUSALS_PENDING_MAX);
    }
}
