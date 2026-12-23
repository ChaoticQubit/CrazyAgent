use crate::prune;
use crate::sdk_storage::HostLog;
use bus_gateway::{EMIT_BATCH_MAX, Emits};
use kernel_storage::StorageError;
use kernel_storage::namespace::PLUGINS;
use kernel_storage::plugin_emits::{self, Admitted, EMIT_PASS};
use kernel_storage::state_log::{Appender, Draft};
use rusqlite::Transaction;
use sdk::Refusal;

#[cfg(test)]
pub(crate) mod tests;

/// The refusal of a batch past its plugin's budget, the one store refusal a plugin sees by
/// its own code.
const BUDGET: &str = "capability_emit_budget";

/// The refusal a plugin sees for every other store or log failure.
const LOG: &str = "capability_emit_log";

/// The schema every plugin event is stored under.
const PLUGIN_EVENT_SCHEMA: u16 = 1;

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

    /// A sink whose floor is the bundled plugins' subscriptions, so a pass never tombstones
    /// an event one of them has not read. Inputs: the log and the time its events carry.
    /// Output: the sink.
    pub fn bundled(log: &'l HostLog<'a, 'c>, at_ms: u64) -> Self {
        Self::new(log, at_ms, &prune::bundled_floor)
    }

    /// Appends a batch as [`Self::append_batch`] does and, when it is refused, takes back the
    /// count of events it appended before the refusal, since the log rolls them back: a
    /// refused batch never spends the request's allowance. Inputs: the open appender, the
    /// plugin id and the events. Output: Ok, or the budget's or the store's refusal.
    fn append(
        &self,
        appender: &mut Appender<'a, 'c>,
        provider: &'static str,
        events: &[(&'static str, &[u8])],
    ) -> Result<(), StorageError> {
        let mark = appender.appended();
        let result = self.append_batch(appender, provider, events);
        if result.is_err() {
            appender.rewind(mark);
        }
        result
    }

    /// Counts a batch against its plugin's budget and appends it, then, on the plugin's first
    /// emit of a minute, runs one pass that tombstones plugin events past the keep days.
    /// Inputs: the open appender, the plugin id and the events. Output: Ok, or the budget's
    /// or the store's refusal, after which the log undoes all of it.
    fn append_batch(
        &self,
        appender: &mut Appender<'a, 'c>,
        provider: &'static str,
        events: &[(&'static str, &[u8])],
    ) -> Result<(), StorageError> {
        let tx = self.log.tx();
        let count = u64::try_from(events.len()).expect("a batch length fits u64");
        let admitted = plugin_emits::admit(tx, provider, self.at_ms, count)?;
        if admitted == Admitted::Refused {
            return Err(StorageError(BUDGET.to_owned()));
        }
        for (kind, body) in events {
            appender.append_plugin(
                provider,
                &Draft {
                    aggregate: PLUGINS,
                    kind,
                    schema: PLUGIN_EVENT_SCHEMA,
                    at_ms: self.at_ms,
                    body,
                },
            )?;
        }
        if admitted == Admitted::FirstOfMinute {
            let days = plugin_emits::keep_days(tx)?;
            let floor = (self.floor)(tx)?;
            plugin_emits::prune(tx, self.at_ms, days, floor, EMIT_PASS)?;
        }
        Ok(())
    }
}

/// Maps a refusal of the log to the plugin's: the budget keeps its code, and any other is
/// `capability_emit_log`, so no store text reaches a plugin. Input: the refusal. Output: the
/// SDK refusal.
fn refusal(error: StorageError) -> Refusal {
    let code = match error.0.as_str() {
        BUDGET => BUDGET,
        _ => LOG,
    };
    Refusal::Failed {
        code: code.to_owned(),
    }
}

impl Emits for HostEmits<'_, '_, '_> {
    fn emitted(
        &self,
        provider: &'static str,
        events: &[(&'static str, &[u8])],
    ) -> Result<(), Refusal> {
        assert!(
            !events.is_empty() && events.len() <= EMIT_BATCH_MAX,
            "the gateway bounds a batch"
        );
        self.log
            .with(|appender| self.append(appender, provider, events))
            .map_err(refusal)
    }
}
