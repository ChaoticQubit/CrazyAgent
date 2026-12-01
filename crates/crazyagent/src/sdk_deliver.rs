use std::collections::BTreeMap;

use bus_gateway::{Caller, Gateway, Grants, Refusals, Switches};
use kernel_storage::plugin_emits::{self, PruneCaps, TICK_PASS, TICK_PASSES_MAX};
use kernel_storage::state_log::page;
use kernel_storage::subscriptions;
use rusqlite::Connection;
use sdk::{Capability, Refusal};

use crate::engine::EngineError;

#[cfg(test)]
mod tests;

/// The most (plugin, stem) subscriptions the dispatcher serves; the cursor table holds at
/// most one row for each.
pub(crate) const SUBSCRIPTIONS_MAX: usize = 64;
/// The refusals in a row after which a record is skipped and counted.
pub(crate) const REFUSALS_MAX: u8 = 3;
/// The most records whose refusals the dispatcher counts at once: one per subscription.
pub(crate) const REFUSALS_TRACKED_MAX: usize = SUBSCRIPTIONS_MAX;

const _: () = assert!(SUBSCRIPTIONS_MAX <= page::PAGE_KINDS_MAX);

/// One record handed to a handler: the event's closed body, or the mark of an event whose
/// body the keep days pruned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Record<'b> {
    Event(&'b [u8]),
    Pruned,
}

/// A handler's refusal of one record: the batch rolls back and is delivered again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refused;

/// A subscriber's handler: called once per record of its subscription, in seq order, with
/// a caller bound to the subscriber, inside the batch's transaction.
pub(crate) trait Deliver {
    /// Handles one record. Inputs: the caller bound to the subscriber, the record's seq,
    /// its bare kind and the record. Output: Ok, or a refusal that redelivers the batch.
    fn on_record(
        &self,
        caller: &Caller<'_>,
        seq: u64,
        kind: &str,
        record: Record<'_>,
    ) -> Result<(), Refused>;
}

/// One subscription: a plugin, the stem it reads, the bare kinds of that stem it takes and
/// its handler.
pub(crate) struct Subscription<'h> {
    pub(crate) plugin: &'static str,
    pub(crate) stem: &'static str,
    pub(crate) kinds: &'static [&'static str],
    pub(crate) handler: &'h dyn Deliver,
}

/// What one delivery step did: the records handed over, the records skipped and the
/// batches committed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Delivered {
    pub(crate) records: u64,
    pub(crate) skipped: u64,
    pub(crate) batches: u64,
}

/// What one prune tick did: the passes it ran and the bodies they tombstoned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Ticked {
    pub(crate) passes: usize,
    pub(crate) tombstoned: u64,
}

/// A refusal sink that keeps nothing: a handler's refused call is its own to answer.
struct Quiet;

impl Refusals for Quiet {
    fn refused(&self, _: &'static str, _: &Capability, _: &Refusal) {}
}

/// The dispatcher's memory between steps: how many times in a row each record was refused.
#[derive(Default)]
pub(crate) struct Dispatcher {
    refusals: BTreeMap<(&'static str, &'static str, u64), u8>,
    #[cfg(test)]
    pub(crate) poison_next: bool,
}

impl Dispatcher {
    /// Starts the cursor of every granted subscription at the log's last seq when it has
    /// none, reading first and writing only when one is missing. Inputs: the store, the
    /// subscriptions and the grants. Output: how many cursors it started, or the store's
    /// refusal.
    pub(crate) fn start(
        db: &mut Connection,
        subscriptions: &[Subscription<'_>],
        grants: &Grants,
    ) -> Result<usize, EngineError> {
        let _ = (db, subscriptions, grants);
        Ok(0)
    }

    /// One delivery step: for each subscription that is on, granted and has records after
    /// its cursor, one immediate transaction that hands each record to its handler, reading
    /// the grants and the switch again for every record, and moves the cursor; then a
    /// settle. A step with no work writes nothing. Inputs: the store, the grants source,
    /// the switches and the subscriptions. Output: what it did, or the store's refusal.
    pub(crate) fn deliver<'g>(
        &mut self,
        db: &mut Connection,
        grants: &dyn Fn() -> &'g Grants,
        switches: &dyn Switches,
        subscriptions: &[Subscription<'_>],
    ) -> Result<Delivered, EngineError> {
        let _ = (
            db,
            grants,
            switches,
            subscriptions,
            &self.refusals,
            Quiet,
            Gateway::new,
        );
        Ok(Delivered::default())
    }
}

/// The prune floor: the seq before the oldest record any active subscription has not yet
/// received, none when no active subscription has one pending. Active is on and granted;
/// a held or dropped subscription holds nothing back. Inputs: the store, the grants, the
/// switches and the subscriptions. Output: the floor, or the store's refusal.
pub(crate) fn floor(
    db: &Connection,
    grants: &Grants,
    switches: &dyn Switches,
    subscriptions: &[Subscription<'_>],
) -> Result<Option<u64>, EngineError> {
    let _ = (
        db,
        grants,
        switches,
        subscriptions,
        subscriptions::NAME_BYTES_MAX,
    );
    Ok(None)
}

/// One prune tick off the emit path: up to [`TICK_PASSES_MAX`] passes of [`TICK_PASS`],
/// each in its own immediate transaction, another only while the last was capped, under
/// the floor; then one settle. It reads first and writes nothing when no pass has work.
/// Inputs: the store, the time, the grants, the switches and the subscriptions. Output:
/// what it did, or the store's refusal.
pub(crate) fn prune_tick(
    db: &mut Connection,
    now_ms: u64,
    grants: &Grants,
    switches: &dyn Switches,
    subscriptions: &[Subscription<'_>],
) -> Result<Ticked, EngineError> {
    let _: (PruneCaps, usize) = (TICK_PASS, TICK_PASSES_MAX);
    let _ = (
        db,
        now_ms,
        grants,
        switches,
        subscriptions,
        plugin_emits::settle,
    );
    Ok(Ticked::default())
}

/// The bundled subscriptions: none until a bundled plugin's manifest subscribes.
pub(crate) const BUNDLED: &[Subscription<'static>] = &[];

/// [`floor`] of the [`BUNDLED`] subscriptions under the bundled grants and the app
/// switches. Input: the store. Output: as [`floor`].
pub(crate) fn bundled_floor(db: &Connection) -> Result<Option<u64>, EngineError> {
    floor(
        db,
        crate::sdk_slice::bundled_grants(),
        crate::app_plugins::switches(),
        BUNDLED,
    )
}
