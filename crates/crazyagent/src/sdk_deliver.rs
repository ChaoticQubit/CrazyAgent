use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bus_gateway::{Caller, Gateway, Grants, Refusals, Switches};
use kernel_storage::plugin_emits::{self, TICK_PASS, TICK_PASSES_MAX};
use kernel_storage::state_log::{Clock, page};
use kernel_storage::subscriptions;
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use sdk::{Capability, Refusal};

use crate::engine::EngineError;
use crate::sdk_emit::{Append, EngineEmits, TxLog};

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

/// A handler's refusal of one record: that record's writes roll back, the records before
/// it commit, and it is delivered again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Refused;

/// A subscriber's handler: called once per record of its subscription, in seq order, with
/// a caller bound to the subscriber, inside the batch's transaction.
pub(crate) trait Deliver {
    /// Handles one record. Inputs: the caller bound to the subscriber, the record's seq,
    /// its bare kind and the record. Output: Ok, or a refusal that redelivers the record.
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
    pub(crate) kinds: Vec<&'static str>,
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

/// The dispatcher's memory between steps: per subscription, the record its handler last
/// refused and how many times in a row.
#[derive(Default)]
pub(crate) struct Dispatcher {
    refusals: BTreeMap<(&'static str, &'static str), (u64, u8)>,
    #[cfg(test)]
    pub(crate) poison_next: bool,
}

/// A store refusal as the engine's error. Input: the refusal. Output: the error.
fn stored(refusal: kernel_storage::StorageError) -> EngineError {
    EngineError::from(refusal)
}

/// A SQLite failure as the engine's error. Input: the failure. Output: the error.
fn sqlite(failure: rusqlite::Error) -> EngineError {
    EngineError(format!("plugin_deliver_store: {failure}"))
}

/// Opens an immediate transaction, none when another writer holds the store past the
/// connection's busy timeout: a busy step is not an error, the next wake runs it. Input:
/// the connection. Output: the transaction, none when busy, or the store's refusal.
fn immediate(db: &mut Connection) -> Result<Option<Transaction<'_>>, EngineError> {
    match db.transaction_with_behavior(TransactionBehavior::Immediate) {
        Ok(tx) => Ok(Some(tx)),
        Err(failure) if failure.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => Ok(None),
        Err(failure) => Err(sqlite(failure)),
    }
}

/// Checks the subscriptions: at most [`SUBSCRIPTIONS_MAX`], one per (plugin, stem), each
/// with 1 to [`page::PAGE_KINDS_MAX`] kinds. Input: the subscriptions. Output: none.
fn check(subscriptions: &[Subscription<'_>]) {
    assert!(subscriptions.len() <= SUBSCRIPTIONS_MAX);
    for (at, subscription) in subscriptions.iter().enumerate() {
        assert!(!subscription.kinds.is_empty() && subscription.kinds.len() <= page::PAGE_KINDS_MAX);
        assert!(
            subscriptions[..at]
                .iter()
                .all(|other| (other.plugin, other.stem) != (subscription.plugin, subscription.stem)),
            "one subscription per plugin and stem"
        );
    }
}

/// The stored kinds of a subscription under its stem's provider. Inputs: the subscription
/// and the provider. Output: the stored kinds.
fn stored_kinds(subscription: &Subscription<'_>, provider: &str) -> Vec<String> {
    subscription
        .kinds
        .iter()
        .map(|kind| format!("plugin.{provider}.{kind}"))
        .collect()
}

/// The bare kind of a stored kind of the provider, none when the provider did not log it.
/// Inputs: the stored kind and the provider. Output: the bare kind.
fn bare<'k>(stored: &'k str, provider: &str) -> Option<&'k str> {
    stored
        .strip_prefix("plugin.")?
        .strip_prefix(provider)?
        .strip_prefix('.')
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
        check(subscriptions);
        let mut missing = Vec::new();
        for subscription in subscriptions {
            if grants.reads_events(subscription.plugin, subscription.stem)
                && subscriptions::read(db, subscription.plugin, subscription.stem)
                    .map_err(stored)?
                    .is_none()
            {
                missing.push(subscription);
            }
        }
        if missing.is_empty() {
            return Ok(0);
        }
        let Some(tx) = immediate(db)? else {
            return Ok(0);
        };
        for subscription in &missing {
            subscriptions::start(&tx, subscription.plugin, subscription.stem).map_err(stored)?;
        }
        tx.commit().map_err(sqlite)?;
        Ok(missing.len())
    }

    /// One delivery step: for each subscription that is on, granted and has records after
    /// its cursor, one immediate transaction that hands each record to its handler in its
    /// own savepoint, reading the grants and the switch again for every record, and moves
    /// the cursor past the records kept; then a settle. A record whose Kind is not its
    /// provider's for this stem alone is skipped. A step with no work writes nothing. A gone grant drops the cursor; a
    /// returning grant starts it again at the log's last seq. Inputs: the store, the grants
    /// source, the switches and the subscriptions. Output: what it did, or the store's
    /// refusal.
    pub(crate) fn deliver<'g>(
        &mut self,
        db: &mut Connection,
        grants: &dyn Fn() -> &'g Grants,
        switches: &dyn Switches,
        subscriptions: &[Subscription<'_>],
    ) -> Result<Delivered, EngineError> {
        check(subscriptions);
        let mut done = Delivered::default();
        for subscription in subscriptions {
            let (plugin, stem) = (subscription.plugin, subscription.stem);
            if !switches.is_on(plugin) {
                continue;
            }
            let held = subscriptions::read(db, plugin, stem).map_err(stored)?;
            if !grants().reads_events(plugin, stem) {
                if held.is_some() {
                    self.refusals.remove(&(plugin, stem));
                    if let Some(tx) = immediate(db)? {
                        subscriptions::drop_cursor(&tx, plugin, stem).map_err(stored)?;
                        tx.commit().map_err(sqlite)?;
                    }
                }
                continue;
            }
            let Some(held) = held else {
                Self::start(db, std::slice::from_ref(subscription), grants())?;
                continue;
            };
            let Some(provider) = grants().provider_of(stem) else {
                continue;
            };
            let kinds = stored_kinds(subscription, provider);
            let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
            let page = page::read(db, &kinds, held.seq).map_err(stored)?;
            if page.events.is_empty() {
                continue;
            }
            self.batch(
                db,
                grants,
                switches,
                subscription,
                provider,
                &page,
                &mut done,
            )?;
        }
        assert!(self.refusals.len() <= REFUSALS_TRACKED_MAX);
        Ok(done)
    }

    /// Delivers one page of one subscription in one immediate transaction, as
    /// [`Dispatcher::deliver`] says. Inputs: the store, the grants source, the switches,
    /// the subscription, its provider when the page was read, the page and the step's
    /// counts. Output: none, or the store's or the log's refusal.
    #[allow(clippy::too_many_arguments)]
    fn batch<'g>(
        &mut self,
        db: &mut Connection,
        grants: &dyn Fn() -> &'g Grants,
        switches: &dyn Switches,
        subscription: &Subscription<'_>,
        provider: &str,
        page: &page::Page,
        done: &mut Delivered,
    ) -> Result<(), EngineError> {
        let (plugin, stem) = (subscription.plugin, subscription.stem);
        let Some(tx) = immediate(db)? else {
            return Ok(());
        };
        let mut last = None;
        let mut records = 0;
        let mut skipped = 0;
        let mut gone = false;
        let mut refused = None;
        {
            let log = TxLog::new(&tx, Append::Own);
            let emits = EngineEmits::new(&log, Clock::System.now_ms());
            for event in &page.events {
                let now = grants();
                if !switches.is_on(plugin) {
                    break;
                }
                if !now.reads_events(plugin, stem) {
                    gone = true;
                    break;
                }
                let kind = bare(&event.kind, provider)
                    .filter(|_| now.provider_of(stem) == Some(provider))
                    .filter(|kind| now.stem_of_kind(provider, kind) == Some(stem));
                let Some(kind) = kind else {
                    skipped += 1;
                    last = Some(event.seq);
                    continue;
                };
                let record = if event.body.is_empty() {
                    Record::Pruned
                } else {
                    Record::Event(&event.body)
                };
                let gateway = Gateway::new(now, &Quiet, switches).with_emits(&emits);
                let caller = gateway.bind(plugin);
                let opened_before = log.is_open();
                tx.execute_batch("SAVEPOINT plugin_deliver")
                    .map_err(sqlite)?;
                let kept = subscription
                    .handler
                    .on_record(&caller, event.seq, kind, record)
                    .is_ok();
                if close_record(&tx, kept).is_err() {
                    log.poison();
                    break;
                }
                if !kept {
                    if !opened_before {
                        log.forget();
                    }
                    refused = Some(event.seq);
                    break;
                }
                records += 1;
                last = Some(event.seq);
            }
            #[cfg(test)]
            if std::mem::take(&mut self.poison_next) {
                log.poison();
            }
            log.healthy()?;
        }
        if last.is_some() || gone {
            if let Some(last) = last {
                subscriptions::advance(&tx, plugin, stem, last, skipped).map_err(stored)?;
            }
            if gone {
                subscriptions::drop_cursor(&tx, plugin, stem).map_err(stored)?;
            }
            tx.commit().map_err(sqlite)?;
            plugin_emits::settle(db).map_err(stored)?;
            done.batches += 1;
            done.records += records;
            done.skipped += skipped;
        } else {
            drop(tx);
        }
        match refused {
            Some(seq) => self.refused(db, subscription, seq, done),
            None => {
                self.refusals.remove(&(plugin, stem));
                Ok(())
            }
        }
    }

    /// Counts a handler's refusal of a record, the records before it already committed
    /// and the refused one rolled back; the [`REFUSALS_MAX`]th in a row skips the record: one line with static ids, the cursor
    /// moves past it and its skipped count goes up. Inputs: the store, the subscription,
    /// the refused seq and the step's counts. Output: none, or the store's refusal.
    fn refused(
        &mut self,
        db: &mut Connection,
        subscription: &Subscription<'_>,
        seq: u64,
        done: &mut Delivered,
    ) -> Result<(), EngineError> {
        let key = (subscription.plugin, subscription.stem);
        let count = match self.refusals.get(&key) {
            Some((last, count)) if *last == seq => count + 1,
            _ => 1,
        };
        assert!(count <= REFUSALS_MAX);
        if count < REFUSALS_MAX {
            self.refusals.insert(key, (seq, count));
            return Ok(());
        }
        self.refusals.remove(&key);
        let Some(tx) = immediate(db)? else {
            self.refusals.insert(key, (seq, count - 1));
            return Ok(());
        };
        subscriptions::advance(&tx, subscription.plugin, subscription.stem, seq, 1)
            .map_err(stored)?;
        tx.commit().map_err(sqlite)?;
        eprintln!("plugin_deliver_record_skipped");
        done.skipped += 1;
        Ok(())
    }
}

/// Closes one record's savepoint: releases it after a kept record, rolls back to it and
/// releases it after a refused one, so a refusal undoes only that record's writes and the
/// accepted records before it commit. A failed close leaves the transaction's state
/// unknown, and the caller poisons the log so the batch rolls back whole. Inputs: the
/// transaction and whether the handler kept the record. Output: Ok, or SQLite's failure.
fn close_record(tx: &rusqlite::Transaction<'_>, kept: bool) -> rusqlite::Result<()> {
    if kept {
        tx.execute_batch("RELEASE plugin_deliver")
    } else {
        tx.execute_batch("ROLLBACK TO plugin_deliver; RELEASE plugin_deliver")
    }
}

/// Whether the store holds the log table yet. Input: the connection. Output: the answer,
/// or the store's refusal.
fn logged(db: &Connection) -> Result<bool, EngineError> {
    db.prepare_cached("SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'state_log'")
        .and_then(|mut statement| statement.query_row([], |_| Ok(())).optional())
        .map(|found| found.is_some())
        .map_err(sqlite)
}

/// The prune floor: the seq before the oldest record any active subscription has not yet
/// received, none when no active subscription has one pending. Active is on and granted;
/// a held or dropped subscription holds nothing back. Each active cursor costs one indexed
/// read of one seq per kind, [`page::PAGE_SQL`] with a limit of 1. Inputs: the store, the
/// grants, the switches and the subscriptions. Output: the floor, or the store's refusal.
pub(crate) fn floor(
    db: &Connection,
    grants: &Grants,
    switches: &dyn Switches,
    subscriptions: &[Subscription<'_>],
) -> Result<Option<u64>, EngineError> {
    check(subscriptions);
    let mut floor: Option<u64> = None;
    for subscription in subscriptions {
        let (plugin, stem) = (subscription.plugin, subscription.stem);
        if !switches.is_on(plugin) || !grants.reads_events(plugin, stem) {
            continue;
        }
        let Some(held) = subscriptions::read(db, plugin, stem).map_err(stored)? else {
            continue;
        };
        let Some(provider) = grants.provider_of(stem) else {
            continue;
        };
        let after =
            i64::try_from(held.seq).map_err(|_| EngineError("plugin_cursor_bounds".to_owned()))?;
        let mut statement = db.prepare_cached(page::PAGE_SQL).map_err(sqlite)?;
        for kind in stored_kinds(subscription, provider) {
            let pending: Option<i64> = statement
                .query_row(rusqlite::params![kind, after, 1], |row| row.get(0))
                .optional()
                .map_err(sqlite)?;
            let Some(pending) = pending.and_then(|seq| u64::try_from(seq).ok()) else {
                continue;
            };
            assert!(pending > held.seq);
            let below = pending - 1;
            floor = Some(floor.map_or(below, |floor| floor.min(below)));
        }
    }
    Ok(floor)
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
    let mut ticked = Ticked::default();
    if !logged(db)? {
        return Ok(ticked);
    }
    let days = plugin_emits::keep_days(db).map_err(stored)?;
    while ticked.passes < TICK_PASSES_MAX {
        let below = floor(db, grants, switches, subscriptions)?;
        if !plugin_emits::pending(db, now_ms, days, below).map_err(stored)? {
            break;
        }
        let Some(tx) = immediate(db)? else {
            break;
        };
        let pass = plugin_emits::prune(&tx, now_ms, days, below, TICK_PASS).map_err(stored)?;
        tx.commit().map_err(sqlite)?;
        ticked.passes += 1;
        ticked.tombstoned += pass.tombstoned;
        if !pass.capped {
            break;
        }
    }
    assert!(ticked.passes <= TICK_PASSES_MAX);
    if ticked.passes > 0 {
        plugin_emits::settle(db).map_err(stored)?;
    }
    Ok(ticked)
}

/// The dispatcher's subscriptions from the bundled grants: per grant that subscribes, one
/// subscription per stem in the order its manifest first names the stem, the bare kinds in
/// manifest order, handed to that plugin's handler. Inputs: the grants and per plugin id
/// its handler. Output: the subscriptions, or `deliver_subscription_without_handler` or
/// `deliver_handler_without_subscription`.
pub(crate) fn subscriptions<'h>(
    grants: &'static [kernel_plugin_host::permission::BundledGrant],
    handlers: &[(&'static str, &'h dyn Deliver)],
) -> Result<Vec<Subscription<'h>>, &'static str> {
    let mut built: Vec<Subscription<'h>> = Vec::new();
    for grant in grants.iter().filter(|grant| !grant.subscribes.is_empty()) {
        let Some((_, handler)) = handlers.iter().find(|(plugin, _)| *plugin == grant.plugin) else {
            return Err("deliver_subscription_without_handler");
        };
        for subscription in grant.subscribes {
            let (stem, kind) = subscription
                .split_once('.')
                .expect("a granted subscription is checked as <stem>.<Kind>");
            match built
                .iter_mut()
                .find(|built| built.plugin == grant.plugin && built.stem == stem)
            {
                Some(built) => built.kinds.push(kind),
                None => built.push(Subscription {
                    plugin: grant.plugin,
                    stem,
                    kinds: vec![kind],
                    handler: *handler,
                }),
            }
        }
    }
    if handlers.iter().any(|(plugin, _)| {
        !grants
            .iter()
            .any(|grant| grant.plugin == *plugin && !grant.subscribes.is_empty())
    }) {
        return Err("deliver_handler_without_subscription");
    }
    if built.len() > SUBSCRIPTIONS_MAX {
        return Err("deliver_subscriptions_too_many");
    }
    check(&built);
    Ok(built)
}

/// The handler of each bundled plugin that subscribes, by plugin id: none until a bundled
/// plugin's manifest subscribes.
const HANDLERS: &[(&str, &dyn Deliver)] = &[];

/// The bundled subscriptions: the generated grants' subscriptions handed to [`HANDLERS`].
/// Output: the subscriptions, or the refusal of [`subscriptions`].
fn bundled() -> Result<Vec<Subscription<'static>>, EngineError> {
    subscriptions(
        &kernel_plugin_host::generated::permissions::BUNDLED_GRANTS,
        HANDLERS,
    )
    .map_err(|code| EngineError(code.to_owned()))
}

/// [`floor`] of the bundled subscriptions under the bundled grants and the app switches.
/// Input: the store. Output: as [`floor`].
pub(crate) fn bundled_floor(db: &Connection) -> Result<Option<u64>, EngineError> {
    floor(
        db,
        crate::sdk_slice::bundled_grants(),
        crate::app_plugins::switches(),
        &bundled()?,
    )
}

/// How often the thread reads the store's `PRAGMA data_version`.
const SAMPLE_EVERY: Duration = Duration::from_millis(250);
/// How often the thread runs a prune tick, besides the one at its start.
const TICK_EVERY_MS: u64 = plugin_emits::MINUTE_MS;

/// The dispatcher's thread, "plugin-deliver": a read-only connection samples
/// `PRAGMA data_version` every [`SAMPLE_EVERY`], and each change runs one delivery step
/// of the bundled subscriptions on a write connection of its own; a prune tick runs at
/// start and every [`TICK_EVERY_MS`]. Dropping it wakes, stops and joins it.
pub(crate) struct Thread {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Thread {
    /// Opens both connections to the engine store and starts the thread; the owner runtime
    /// has started the store, so its own writes are admitted. Input: the engine root
    /// holding `engine.db`. Output: the thread, or `plugin_deliver_unavailable`.
    pub(crate) fn start(root: &Path) -> Result<Self, EngineError> {
        let unavailable = || EngineError("plugin_deliver_unavailable".to_owned());
        let db = crate::landing::open(root).map_err(|_| unavailable())?;
        let sampler = Connection::open_with_flags(
            root.join("engine.db"),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|_| unavailable())?;
        sampler
            .busy_timeout(SAMPLE_EVERY)
            .map_err(|_| unavailable())?;
        let stop = Arc::new(AtomicBool::new(false));
        let stops = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("plugin-deliver".into())
            .spawn(move || run(db, &sampler, &stops))
            .map_err(|_| unavailable())?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

/// The store's `PRAGMA data_version`. Input: the connection. Output: the value.
fn data_version(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("PRAGMA data_version", [], |row| row.get(0))
}

/// Logs a failed step with its static code; the next wake or tick runs again. Inputs:
/// the step's name and its result. Output: none.
fn logged_failure<T>(step: &str, result: Result<T, EngineError>) {
    if let Err(problem) = result {
        eprintln!(
            "plugin_deliver_{step}_failed cause={}",
            crate::protocol::plain_code(&problem.0)
        );
    }
}

/// The thread's loop: starts the cursors and runs a prune tick, then until stopped wakes
/// every [`SAMPLE_EVERY`], delivers once per change of `data_version` and ticks every
/// [`TICK_EVERY_MS`]. A read error of the sampler ends the loop. Inputs: the write
/// connection, the sampler and the stop flag. Output: none.
fn run(mut db: Connection, sampler: &Connection, stop: &AtomicBool) {
    let grants = crate::sdk_slice::bundled_grants();
    let switches = crate::app_plugins::switches();
    let mut dispatcher = Dispatcher::default();
    let subscribed = match bundled() {
        Ok(subscribed) => subscribed,
        Err(problem) => {
            logged_failure::<()>("subscriptions", Err(problem));
            Vec::new()
        }
    };
    let subscribed = subscribed.as_slice();
    logged_failure("start", Dispatcher::start(&mut db, subscribed, grants));
    let mut ticked_at = Clock::System.now_ms();
    logged_failure(
        "tick",
        prune_tick(&mut db, ticked_at, grants, switches, subscribed),
    );
    let Ok(mut last) = data_version(sampler) else {
        return;
    };
    while !stop.load(Ordering::SeqCst) {
        std::thread::park_timeout(SAMPLE_EVERY);
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(now) = data_version(sampler) else {
            return;
        };
        if now != last {
            last = now;
            logged_failure(
                "step",
                dispatcher.deliver(&mut db, &|| grants, switches, subscribed),
            );
        }
        let at = Clock::System.now_ms();
        if at.saturating_sub(ticked_at) >= TICK_EVERY_MS || at < ticked_at {
            ticked_at = at;
            logged_failure(
                "tick",
                prune_tick(&mut db, at, grants, switches, subscribed),
            );
        }
    }
}
