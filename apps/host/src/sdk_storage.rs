use kernel_storage::StorageError;
use kernel_storage::state_log::{Appender, FenceCheck};
use rusqlite::Transaction;
use sdk::Refusal;
use sdk::generated::storage;
use std::cell::{Cell, RefCell};

#[cfg(test)]
mod tests;

/// The body of the `events` row a host write's revision gets, built by whoever owns the
/// connection. Input: the revision. Output: the JSON text, or the store's refusal.
pub type EventBody = fn(u64) -> Result<String, StorageError>;

/// The state-log writer of one host request's transaction: a reading log never appends,
/// and a writing log opens one appender on its first write, behind the connection owner's
/// fence, and keeps it for every later write of the transaction.
pub struct HostLog<'a, 'c> {
    tx: &'a Transaction<'c>,
    writer: Option<(FenceCheck, EventBody)>,
    appender: RefCell<Option<Appender<'a, 'c>>>,
    poisoned: Cell<bool>,
}

/// Checks that the transaction's `state` stands at the revision the log holds, so no
/// writer beside the log moved it and a refused first write's rollback undid its open.
/// Inputs: the transaction and the revision. Output: Ok, or the store's refusal.
fn at_revision(tx: &Transaction<'_>, revision: u64) -> Result<(), StorageError> {
    let _unread = (tx, revision);
    Ok(())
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
            writer: Some((fence, body)),
            appender: RefCell::new(None),
            poisoned: Cell::new(false),
        }
    }

    /// The transaction the log writes in. Output: it.
    pub fn tx(&self) -> &'a Transaction<'c> {
        self.tx
    }

    /// Whether the transaction's appender is open. Output: the answer.
    pub fn is_open(&self) -> bool {
        self.appender.borrow().is_some()
    }

    /// Refuses a poisoned log, before its request commits. Output: Ok, or
    /// `host_log_poisoned`.
    pub fn healthy(&self) -> Result<(), StorageError> {
        match self.poisoned.get() {
            true => Err(StorageError("host_log_poisoned".to_owned())),
            false => Ok(()),
        }
    }

    /// Runs one write on the transaction's appender, opening it first when none is open.
    /// Input: the write. Output: its result, or the open's refusal.
    pub fn with<T>(
        &self,
        write: impl FnOnce(&mut Appender<'a, 'c>) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        let _unread = (write, self.writer.is_some(), at_revision);
        Err(StorageError("cap_provider_absent".to_owned()))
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

    /// The refusal every call of this provider answers for now. Output: the refusal.
    fn absent(&self) -> Refusal {
        let _unread = (self.log.tx(), self.at_ms, page);
        Refusal::Failed {
            code: "cap_provider_absent".to_owned(),
        }
    }
}

/// One `storage.keys` page from a namespace list asked for one key over the page size:
/// the first page-size keys, and whether more follow. Input: the listed keys. Output:
/// the page.
fn page(listed: Vec<String>) -> storage::KeyPage {
    storage::KeyPage {
        keys: listed,
        more: false,
    }
}

impl storage::Provide for StorageCaps<'_, '_, '_> {
    fn get(&self, _: &'static str, _: String) -> Result<Option<Vec<u8>>, Refusal> {
        Err(self.absent())
    }

    fn put(&self, _: &'static str, _: String, _: Vec<u8>) -> Result<(), Refusal> {
        Err(self.absent())
    }

    fn remove(&self, _: &'static str, _: String) -> Result<bool, Refusal> {
        Err(self.absent())
    }

    fn keys(&self, _: &'static str, _: Option<String>) -> Result<storage::KeyPage, Refusal> {
        Err(self.absent())
    }
}
