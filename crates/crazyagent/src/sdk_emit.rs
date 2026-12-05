use std::cell::{Cell, RefCell};

use bus_gateway::{EMIT_BATCH_MAX, Emits};
use kernel_storage::plugin_emits::{self, Admitted};
use kernel_storage::state_log::{Appender, Draft};
use rusqlite::Transaction;
use sdk::Refusal;

use crate::engine::EngineError;
use crate::state_log::Aggregate;

#[cfg(test)]
mod tests;

/// The schema every plugin event is logged under: its body is the generated event's
/// closed JSON, versioned by its `.cap` file, not by the log.
pub(crate) const PLUGIN_EVENT_SCHEMA: u16 = 1;

/// How a transaction's events reach the log: inside an owner request whose signed next
/// revision the first append moves `state` to, as the engine's own writer, which moves
/// `state` once for the transaction and writes its `events` row, or not at all, for a read
/// transaction, where every append is refused before any statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Append {
    Request { next: u64 },
    Own,
    Read,
}

/// The one appender of a transaction, opened on its first append behind the store's
/// engine fence and kept for every later one, so plugin emits and engine appends of the
/// same transaction share one revision whatever their order.
pub(crate) struct TxLog<'a, 'c> {
    tx: &'a Transaction<'c>,
    mode: Append,
    appender: RefCell<Option<Appender<'a, 'c>>>,
    poisoned: Cell<bool>,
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
            poisoned: Cell::new(false),
        }
    }

    /// Marks the transaction's log unusable after a savepoint could not be closed, or the
    /// connection was found in autocommit, so the transaction's state is unknown: every
    /// later emit and append refuses, and the request fails. Output: none.
    pub(crate) fn poison(&self) {
        self.poisoned.set(true);
    }

    /// Whether the log was poisoned. Output: the answer.
    pub(crate) fn is_poisoned(&self) -> bool {
        self.poisoned.get()
    }

    /// Refuses a poisoned log, for a caller that must fail its request before it commits.
    /// Output: Ok, or `plugin_emit_log_poisoned`.
    pub(crate) fn healthy(&self) -> Result<(), EngineError> {
        if self.is_poisoned() {
            return Err(EngineError("plugin_emit_log_poisoned".to_owned()));
        }
        Ok(())
    }

    /// The transaction the log writes in. Output: the transaction.
    pub(crate) fn tx(&self) -> &'a Transaction<'c> {
        self.tx
    }

    /// Runs one write on the transaction's appender, opening it by the log's mode first
    /// when none is open. Input: the write. Output: its result, or the open's refusal.
    pub(crate) fn with<T>(
        &self,
        write: impl FnOnce(&mut Appender<'a, 'c>) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        self.with_open(|| self.open(), write)
    }

    /// Runs one write on the transaction's appender, opening it with the writer's own open
    /// only when none is open, so an owner writer that moves `state` itself keeps its order
    /// when it is first and joins the open appender when a plugin emit came first. Inputs:
    /// the open and the write. Output: the write's result, or the open's refusal.
    pub(crate) fn with_open<T>(
        &self,
        open: impl FnOnce() -> Result<Appender<'a, 'c>, EngineError>,
        write: impl FnOnce(&mut Appender<'a, 'c>) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        if self.mode == Append::Read {
            return Err(EngineError("state_log_read_transaction".to_owned()));
        }
        self.healthy()?;
        let mut slot = self.appender.borrow_mut();
        if slot.is_none() {
            *slot = Some(open()?);
        }
        let appender = slot.as_mut().expect("the appender was just opened");
        if let Append::Request { next } = self.mode {
            assert_eq!(
                appender.revision(),
                next,
                "a request logs at its next revision"
            );
        }
        write(appender)
    }

    /// Whether the transaction's appender is open. Output: the answer.
    pub(crate) fn is_open(&self) -> bool {
        self.appender.borrow().is_some()
    }

    /// Drops the appender after a rollback undid its open. Output: none.
    pub(crate) fn forget(&self) {
        *self.appender.borrow_mut() = None;
    }

    /// Opens the appender behind the store's engine fence: an owner request moves `state`
    /// from the revision before its next to it, as every owner writer does, and the own
    /// writer moves `state` once. Output: the appender, or the fence's or the log's
    /// refusal.
    fn open(&self) -> Result<Appender<'a, 'c>, EngineError> {
        match self.mode {
            Append::Request { next } => {
                let store = crate::worktrees::log::read_store_fence(self.tx)?;
                crate::state_log::owner_moving(self.tx, next, store)
            }
            Append::Own => {
                crate::state_log::own(self.tx, crate::worktrees::log::store_fence(self.tx)?)
            }
            Append::Read => unreachable!("a read transaction never opens an appender"),
        }
    }
}

/// The engine's emit sink for one transaction: it counts a call's events against the
/// emitting plugin's budget and appends them under `Plugins` as `plugin.<id>.<Kind>`, all
/// in a savepoint, so a refused call leaves the transaction as it was and usable.
pub(crate) struct EngineEmits<'l, 'a, 'c> {
    log: &'l TxLog<'a, 'c>,
    at_ms: u64,
    close: Close,
    floor: Floor<'l>,
}

/// The prune floor an emit pass stops under: the seq before the oldest record an active
/// subscription has not yet received, none when nothing is pending. Input: the
/// transaction. Output: the floor, or the store's refusal.
pub(crate) type Floor<'l> = &'l dyn Fn(&Transaction<'_>) -> Result<Option<u64>, EngineError>;

/// The floor of the bundled subscriptions under the bundled grants and the app switches.
/// Input: the transaction. Output: as [`Floor`].
fn bundled_floor(tx: &Transaction<'_>) -> Result<Option<u64>, EngineError> {
    crate::sdk_deliver::bundled_floor(tx)
}

/// Closes the emit's savepoint: releases it after a kept call, rolls back to it and
/// releases it after a refused one. Inputs: the transaction and whether the call was kept.
/// Output: Ok, or SQLite's failure, after which the transaction's state is unknown.
type Close = fn(&Transaction<'_>, bool) -> rusqlite::Result<()>;

/// The savepoint close every engine sink runs. Inputs and output: as [`Close`].
fn close_savepoint(tx: &Transaction<'_>, kept: bool) -> rusqlite::Result<()> {
    if kept {
        tx.execute_batch("RELEASE plugin_emit")
    } else {
        tx.execute_batch("ROLLBACK TO plugin_emit; RELEASE plugin_emit")
    }
}

impl<'l, 'a, 'c> EngineEmits<'l, 'a, 'c> {
    /// The sink of one transaction's log at one time. Inputs: the log and the time its
    /// events carry. Output: the sink.
    pub(crate) fn new(log: &'l TxLog<'a, 'c>, at_ms: u64) -> Self {
        Self {
            log,
            at_ms,
            close: close_savepoint,
            floor: &bundled_floor,
        }
    }

    /// The same sink with another prune floor, so a row can name its own subscriptions.
    /// Input: the floor. Output: the sink.
    #[cfg(test)]
    pub(crate) fn with_floor(self, floor: Floor<'l>) -> Self {
        Self { floor, ..self }
    }

    /// The same sink with another savepoint close, so a row can make the close fail.
    /// Input: the close. Output: the sink.
    #[cfg(test)]
    pub(crate) fn with_close(self, close: Close) -> Self {
        Self { close, ..self }
    }

    /// Counts and appends the events inside the open savepoint, then, on the plugin's first
    /// emit of a minute, runs one pass that tombstones plugin events past the owner's keep
    /// days, in every build whatever the dev compaction switch. A store or log failure
    /// reaches the plugin only as `capability_emit_log`, never as the store's own text.
    /// Inputs: the plugin id and the events. Output: Ok, `capability_emit_budget` or
    /// `capability_emit_log`.
    fn append(
        &self,
        provider: &'static str,
        events: &[(&'static str, &[u8])],
    ) -> Result<(), Refusal> {
        let count = u64::try_from(events.len()).expect("a batch length fits u64");
        let admitted =
            kernel_storage::plugin_emits::admit(self.log.tx(), provider, self.at_ms, count)
                .map_err(|_| failed("capability_emit_log"))?;
        if admitted == Admitted::Refused {
            return Err(failed("capability_emit_budget"));
        }
        self.log
            .with(|appender| {
                for (plugin_kind, body) in events {
                    appender.append_plugin(
                        provider,
                        &Draft {
                            aggregate: Aggregate::Plugins.into(),
                            kind: plugin_kind,
                            schema: PLUGIN_EVENT_SCHEMA,
                            at_ms: self.at_ms,
                            body,
                        },
                    )?;
                }
                Ok(())
            })
            .map_err(|_| failed("capability_emit_log"))?;
        if admitted == Admitted::FirstOfMinute {
            let tx = self.log.tx();
            let days = plugin_emits::keep_days(tx).map_err(|_| failed("capability_emit_log"))?;
            let floor = (self.floor)(tx).map_err(|_| failed("capability_emit_log"))?;
            plugin_emits::prune(tx, self.at_ms, days, floor, plugin_emits::EMIT_PASS)
                .map_err(|_| failed("capability_emit_log"))?;
        }
        Ok(())
    }
}

impl Emits for EngineEmits<'_, '_, '_> {
    fn emitted(
        &self,
        provider: &'static str,
        events: &[(&'static str, &[u8])],
    ) -> Result<(), Refusal> {
        assert!(!events.is_empty() && events.len() <= EMIT_BATCH_MAX);
        if self.log.mode == Append::Read || self.log.is_poisoned() {
            return Err(failed("capability_emit_log"));
        }
        let tx = self.log.tx();
        if tx.is_autocommit() {
            self.log.poison();
            return Err(failed("capability_emit_log"));
        }
        let opened_before = self.log.is_open();
        tx.execute_batch("SAVEPOINT plugin_emit")
            .map_err(|_| failed("capability_emit_log"))?;
        let appended = self.append(provider, events);
        if (self.close)(tx, appended.is_ok()).is_err() {
            self.log.poison();
            return Err(failed("capability_emit_log"));
        }
        if appended.is_err() && !opened_before {
            self.log.forget();
        }
        appended
    }
}

/// The `Failed` refusal of a code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}
