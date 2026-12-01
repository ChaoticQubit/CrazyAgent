use std::cell::RefCell;

use bus_gateway::{EMIT_BATCH_MAX, Emits};
use kernel_storage::state_log::{Appender, Draft};
use rusqlite::{OptionalExtension, Transaction};
use sdk::Refusal;

use crate::engine::EngineError;
use crate::state_log::Aggregate;

#[cfg(test)]
mod tests;

/// The schema every plugin event is logged under: its body is the generated event's
/// closed JSON, versioned by its `.cap` file, not by the log.
pub(crate) const PLUGIN_EVENT_SCHEMA: u16 = 1;

/// How a transaction's events reach the log: inside an owner request whose signed next
/// revision the first append moves `state` to, or as the engine's own writer, which moves
/// `state` once for the transaction and writes its `events` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Append {
    Request { next: u64 },
    Own,
}

/// The one appender of a transaction, opened on its first append behind the store's
/// engine fence and kept for every later one, so plugin emits and engine appends of the
/// same transaction share one revision whatever their order.
pub(crate) struct TxLog<'a, 'c> {
    tx: &'a Transaction<'c>,
    mode: Append,
    appender: RefCell<Option<Appender<'a, 'c>>>,
}

impl<'a, 'c> TxLog<'a, 'c> {
    /// The log of a transaction, with no appender open yet. Inputs: the transaction and
    /// how it appends. Output: the log.
    pub(crate) fn new(tx: &'a Transaction<'c>, mode: Append) -> Self {
        assert!(!matches!(mode, Append::Request { next: 0 }));
        Self {
            tx,
            mode,
            appender: RefCell::new(None),
        }
    }

    /// The transaction the log writes in. Output: the transaction.
    pub(crate) fn tx(&self) -> &'a Transaction<'c> {
        self.tx
    }

    /// Runs one write on the transaction's appender, opening it first when none is open.
    /// Input: the write. Output: its result, or the open's refusal.
    pub(crate) fn with<T>(
        &self,
        write: impl FnOnce(&mut Appender<'a, 'c>) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        let mut slot = self.appender.borrow_mut();
        if slot.is_none() {
            *slot = Some(self.open()?);
        }
        write(slot.as_mut().expect("the appender was just opened"))
    }

    /// Whether the transaction's appender is open. Output: the answer.
    fn is_open(&self) -> bool {
        self.appender.borrow().is_some()
    }

    /// Drops the appender after a rollback undid its open. Output: none.
    fn forget(&self) {
        *self.appender.borrow_mut() = None;
    }

    /// Opens the appender by the `state` revision now: an owner request moves `state` to
    /// its next revision when it is one before it, and opens there when it is already
    /// there; the own writer moves `state` once. Output: the appender, or the fence's or
    /// the log's refusal.
    fn open(&self) -> Result<Appender<'a, 'c>, EngineError> {
        let fence = crate::worktrees::log::store_fence(self.tx)?;
        match self.mode {
            Append::Request { next } => {
                let state: Option<i64> = self
                    .tx
                    .prepare_cached("SELECT revision FROM state WHERE id=1")
                    .and_then(|mut statement| statement.query_row([], |row| row.get(0)).optional())
                    .map_err(|_| EngineError("state_log_revision_stale".to_owned()))?;
                let state = state.and_then(|state| u64::try_from(state).ok());
                if state.is_some_and(|state| state.checked_add(1) == Some(next)) {
                    crate::state_log::owner_moving(self.tx, next, fence)
                } else {
                    crate::state_log::owner(self.tx, next, fence)
                }
            }
            Append::Own => crate::state_log::own(self.tx, fence),
        }
    }
}

/// The engine's emit sink for one transaction: it counts a call's events against the
/// emitting plugin's budget and appends them under `Plugins` as `plugin.<id>.<Kind>`, all
/// in a savepoint, so a refused call leaves the transaction as it was and usable.
pub(crate) struct EngineEmits<'l, 'a, 'c> {
    log: &'l TxLog<'a, 'c>,
    at_ms: u64,
}

impl<'l, 'a, 'c> EngineEmits<'l, 'a, 'c> {
    /// The sink of one transaction's log at one time. Inputs: the log and the time its
    /// events carry. Output: the sink.
    pub(crate) fn new(log: &'l TxLog<'a, 'c>, at_ms: u64) -> Self {
        Self { log, at_ms }
    }

    /// Counts and appends the events inside the open savepoint. A store or log failure
    /// reaches the plugin only as `capability_emit_log`, never as the store's own text.
    /// Inputs: the plugin id and the events. Output: Ok, `capability_emit_budget` or
    /// `capability_emit_log`.
    fn append(
        &self,
        provider: &'static str,
        events: &[(&'static str, &[u8])],
    ) -> Result<(), Refusal> {
        let count = u64::try_from(events.len()).expect("a batch length fits u64");
        let counted =
            kernel_storage::plugin_emits::admit(self.log.tx(), provider, self.at_ms, count)
                .map_err(|_| failed("capability_emit_log"))?;
        if !counted {
            return Err(failed("capability_emit_budget"));
        }
        self.log
            .with(|appender| {
                for (kind, body) in events {
                    appender.append_plugin(
                        provider,
                        &Draft {
                            aggregate: Aggregate::Plugins.into(),
                            kind,
                            schema: PLUGIN_EVENT_SCHEMA,
                            at_ms: self.at_ms,
                            body,
                        },
                    )?;
                }
                Ok(())
            })
            .map_err(|_| failed("capability_emit_log"))
    }
}

impl Emits for EngineEmits<'_, '_, '_> {
    fn emitted(
        &self,
        provider: &'static str,
        events: &[(&'static str, &[u8])],
    ) -> Result<(), Refusal> {
        assert!(!events.is_empty() && events.len() <= EMIT_BATCH_MAX);
        let tx = self.log.tx();
        let opened_before = self.log.is_open();
        tx.execute_batch("SAVEPOINT plugin_emit")
            .map_err(|_| failed("capability_emit_log"))?;
        let appended = self.append(provider, events);
        let closed = if appended.is_ok() {
            tx.execute_batch("RELEASE plugin_emit")
        } else {
            tx.execute_batch("ROLLBACK TO plugin_emit; RELEASE plugin_emit")
        };
        if appended.is_err() && !opened_before {
            self.log.forget();
        }
        closed.map_err(|_| failed("capability_emit_log"))?;
        appended
    }
}

/// The `Failed` refusal of a code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}
