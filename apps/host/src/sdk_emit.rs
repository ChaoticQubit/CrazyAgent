use crate::sdk_storage::HostLog;
use bus_gateway::Emits;
use kernel_storage::StorageError;
use rusqlite::Transaction;
use sdk::Refusal;

#[cfg(test)]
mod tests;

/// The prune floor an emit pass stops under: the seq before the oldest record an active
/// subscription has not yet received, none when nothing is pending. Input: the request's
/// transaction. Output: the floor, or the store's refusal.
pub type Floor<'l> = &'l dyn Fn(&Transaction<'_>) -> Result<Option<u64>, StorageError>;

/// The host's sink for plugin events inside one request: each batch is counted against the
/// plugin's budget and appended through the request's log, all or none.
pub struct HostEmits<'l, 'a, 'c> {
    log: &'l HostLog<'a, 'c>,
    at_ms: u64,
    floor: Floor<'l>,
}

impl<'l, 'a, 'c> HostEmits<'l, 'a, 'c> {
    /// A sink over a request's log. The caller must name the real floor: a floor of none
    /// lets the pass tombstone an old event that a subscriber has not read. Inputs: the log,
    /// the time its events carry and the floor. Output: the sink.
    pub fn new(log: &'l HostLog<'a, 'c>, at_ms: u64, floor: Floor<'l>) -> Self {
        Self { log, at_ms, floor }
    }
}

impl Emits for HostEmits<'_, '_, '_> {
    fn emitted(&self, _: &'static str, _: &[(&'static str, &[u8])]) -> Result<(), Refusal> {
        let _ = (self.log, self.at_ms, self.floor);
        Err(Refusal::Failed {
            code: "host_emit_unbuilt".to_owned(),
        })
    }
}
