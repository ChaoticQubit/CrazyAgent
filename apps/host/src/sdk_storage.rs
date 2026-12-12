use kernel_storage::StorageError;
use kernel_storage::namespace::{self, Namespace, PLUGINS};
use kernel_storage::state_log::{AggregateName, Appender, FenceCheck};
use rusqlite::Transaction;
use sdk::Refusal;
use sdk::generated::storage;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[cfg(test)]
mod tests;

/// The body of the `events` row a host write's revision gets, built by whoever owns the
/// connection. Input: the revision. Output: the JSON text, or the store's refusal.
pub type EventBody = fn(u64) -> Result<String, StorageError>;

/// The namespace refusals that are the plugin's own input, answered `Rejected`; every
/// other store refusal is `Failed`.
const REJECTED_CODES: [&str; 3] = [
    "namespace_key_bounds",
    "namespace_value_bounds",
    "namespace_full",
];

/// The savepoint each host write runs in, so a refused write leaves the request's
/// transaction as it was.
const SAVEPOINT: &str = "plugin_storage";

/// What a writing log opens its appender with: the connection owner's fence, shared so a
/// later write can open again after a refused first write was rolled back, and the
/// `events` body builder.
struct Writer {
    fence: Rc<FenceCheck>,
    body: EventBody,
}

/// The state-log writer of one host request's transaction: a reading log never appends,
/// and a writing log opens one appender on its first write, behind the connection owner's
/// fence, and keeps it for every later write of the transaction.
pub struct HostLog<'a, 'c> {
    tx: &'a Transaction<'c>,
    writer: Option<Writer>,
    appender: RefCell<Option<Appender<'a, 'c>>>,
    poisoned: Cell<bool>,
}

/// The aggregate names the host writes and reads back: the plugins' namespaces only.
/// Input: the stored name. Output: it, or none.
pub(crate) fn known(name: &str) -> Option<AggregateName> {
    (name == PLUGINS.name()).then_some(PLUGINS)
}

/// A refusal of the host log with a code. Input: the code. Output: the refusal.
fn code(text: &str) -> StorageError {
    StorageError(text.to_owned())
}

/// The transaction's `state` revision. Input: the transaction. Output: it, or the
/// store's refusal.
fn state_revision(tx: &Transaction<'_>) -> Result<u64, StorageError> {
    let revision: i64 = tx
        .query_row("SELECT revision FROM state WHERE id=1", [], |row| {
            row.get(0)
        })
        .map_err(|failed| StorageError(failed.to_string()))?;
    u64::try_from(revision).map_err(|_| code("host_log_revision"))
}

/// Checks that the transaction's `state` stands at the revision the log holds, so no
/// writer beside the log moved it and a refused first write's rollback undid its open.
/// Inputs: the transaction and the revision. Output: Ok, or the store's refusal.
fn at_revision(tx: &Transaction<'_>, revision: u64) -> Result<(), StorageError> {
    let state = state_revision(tx)?;
    assert_eq!(state, revision, "the state stands at the log's revision");
    Ok(())
}

/// Closes one write's savepoint: releases it after a kept write, rolls back to it and
/// releases it after a refused one. Inputs: the transaction and whether the write is kept.
/// Output: Ok, or SQLite's failure, after which the transaction's state is unknown.
fn close_savepoint(tx: &Transaction<'_>, kept: bool) -> rusqlite::Result<()> {
    match kept {
        true => tx.execute_batch(&format!("RELEASE {SAVEPOINT}")),
        false => tx.execute_batch(&format!("ROLLBACK TO {SAVEPOINT}; RELEASE {SAVEPOINT}")),
    }
}

impl<'a, 'c> HostLog<'a, 'c> {
    /// A log that never appends. Input: the request's transaction. Output: the log.
    pub fn reading(tx: &'a Transaction<'c>) -> Self {
        Self {
            tx,
            writer: None,
            appender: RefCell::new(None),
            poisoned: Cell::new(false),
        }
    }

    /// A log that appends behind a fence. Inputs: the request's transaction, the fence
    /// and the `events` body builder. Output: the log.
    pub fn writing(tx: &'a Transaction<'c>, fence: FenceCheck, body: EventBody) -> Self {
        Self {
            tx,
            writer: Some(Writer {
                fence: Rc::new(fence),
                body,
            }),
            appender: RefCell::new(None),
            poisoned: Cell::new(false),
        }
    }

    /// The transaction the log writes in. Output: it.
    pub fn tx(&self) -> &'a Transaction<'c> {
        self.tx
    }

    /// Whether the log may append. Output: the answer.
    pub fn writes(&self) -> bool {
        self.writer.is_some()
    }

    /// Whether the transaction's appender is open. Output: the answer.
    pub fn is_open(&self) -> bool {
        self.appender.borrow().is_some()
    }

    /// Refuses a poisoned log, before its request commits. Output: Ok, or
    /// `host_log_poisoned`.
    pub fn healthy(&self) -> Result<(), StorageError> {
        match self.poisoned.get() {
            true => Err(code("host_log_poisoned")),
            false => Ok(()),
        }
    }

    /// Runs one write on the transaction's appender inside its own savepoint, opening the
    /// appender first when none is open. A refused write is rolled back, and an appender
    /// it opened is forgotten; a savepoint that cannot close poisons the log. Input: the
    /// write. Output: its result, or the log's refusal.
    pub fn with<T>(
        &self,
        write: impl FnOnce(&mut Appender<'a, 'c>) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        let Some(writer) = &self.writer else {
            return Err(code("host_log_read"));
        };
        self.healthy()?;
        if self.tx.is_autocommit() {
            self.poisoned.set(true);
            return Err(code("host_log_poisoned"));
        }
        let opened_before = self.is_open();
        let before = match opened_before {
            true => None,
            false => Some(state_revision(self.tx)?),
        };
        self.tx
            .execute_batch(&format!("SAVEPOINT {SAVEPOINT}"))
            .map_err(|failed| StorageError(failed.to_string()))?;
        let written = self.write_open(writer, write);
        if close_savepoint(self.tx, written.is_ok()).is_err() {
            self.poisoned.set(true);
            return Err(code("host_log_poisoned"));
        }
        if let (Err(_), Some(before)) = (&written, before) {
            self.forget();
            at_revision(self.tx, before)?;
        }
        written
    }

    /// Runs one write on the open appender, after checking it still stands at the
    /// transaction's revision, or on a new one opened behind the fence. Inputs: the writer
    /// and the write. Output: its result, or the open's refusal.
    fn write_open<T>(
        &self,
        writer: &Writer,
        write: impl FnOnce(&mut Appender<'a, 'c>) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        let mut slot = self.appender.borrow_mut();
        if let Some(open) = slot.as_ref() {
            at_revision(self.tx, open.revision())?;
        }
        let appender = match slot.take() {
            Some(open) => open,
            None => {
                let fence = Rc::clone(&writer.fence);
                let check: FenceCheck = Box::new(move |tx| fence(tx));
                Appender::own(self.tx, check, known, writer.body)?
            }
        };
        write(slot.insert(appender))
    }

    /// Drops the appender after a rollback undid its open. Output: none.
    fn forget(&self) {
        *self.appender.borrow_mut() = None;
    }
}

/// The host's provider of `storage.*` inside one request: a plugin reaches only its own
/// namespace, named by the caller id the bus sets, and writes through the request's log.
pub struct StorageCaps<'l, 'a, 'c> {
    log: &'l HostLog<'a, 'c>,
    at_ms: u64,
}

impl<'l, 'a, 'c> StorageCaps<'l, 'a, 'c> {
    /// A provider over a request's log. Inputs: the log and the time its events carry.
    /// Output: the provider.
    pub fn new(log: &'l HostLog<'a, 'c>, at_ms: u64) -> Self {
        Self { log, at_ms }
    }

    /// The request's log when it may append, or `storage_read_only`. Output: it.
    fn writing(&self) -> Result<&'l HostLog<'a, 'c>, Refusal> {
        match self.log.writes() {
            true => Ok(self.log),
            false => Err(Refusal::Rejected {
                code: "storage_read_only".to_owned(),
            }),
        }
    }
}

/// Maps a store refusal to the plugin's: a namespace bound is the plugin's input,
/// `Rejected`; anything else is `Failed`; the code text is unchanged. Input: the refusal.
/// Output: the SDK refusal.
fn refusal(error: StorageError) -> Refusal {
    match REJECTED_CODES.contains(&error.0.as_str()) {
        true => Refusal::Rejected { code: error.0 },
        false => Refusal::Failed { code: error.0 },
    }
}

/// The namespace of the calling plugin. Input: the caller id the bus set. Output: it.
fn own(caller: &str) -> Result<Namespace, Refusal> {
    Namespace::for_plugin(caller).map_err(refusal)
}

/// One `storage.keys` page from a namespace list asked for one key over the page size:
/// the first page-size keys, and whether more follow. Input: the listed keys. Output:
/// the page.
fn page(mut listed: Vec<String>) -> storage::KeyPage {
    assert!(
        listed.len() <= sdk::LIST_ITEMS_MAX + 1,
        "the namespace list keeps its limit"
    );
    let more = listed.len() > sdk::LIST_ITEMS_MAX;
    listed.truncate(sdk::LIST_ITEMS_MAX);
    storage::KeyPage { keys: listed, more }
}

impl storage::Provide for StorageCaps<'_, '_, '_> {
    fn get(&self, caller: &'static str, key: String) -> Result<Option<Vec<u8>>, Refusal> {
        namespace::get(self.log.tx(), &own(caller)?, &key).map_err(refusal)
    }

    fn put(&self, caller: &'static str, key: String, value: Vec<u8>) -> Result<(), Refusal> {
        let log = self.writing()?;
        let ns = own(caller)?;
        log.with(|appender| namespace::put(appender, &ns, &key, &value, self.at_ms))
            .map_err(refusal)
    }

    fn remove(&self, caller: &'static str, key: String) -> Result<bool, Refusal> {
        let log = self.writing()?;
        let ns = own(caller)?;
        log.with(|appender| namespace::delete(appender, &ns, &key, self.at_ms))
            .map_err(refusal)
    }

    fn keys(
        &self,
        caller: &'static str,
        after: Option<String>,
    ) -> Result<storage::KeyPage, Refusal> {
        let ns = own(caller)?;
        let listed = namespace::list(
            self.log.tx(),
            &ns,
            after.as_deref(),
            sdk::LIST_ITEMS_MAX + 1,
        )
        .map_err(refusal)?;
        Ok(page(listed))
    }
}
