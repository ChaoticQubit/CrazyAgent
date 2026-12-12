use crate::gateway::bundled_grants;
use crate::serving::Serving;
use bus_gateway::Grants;
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use kernel_plugin_host::permission::BundledGrant;
use kernel_storage::StorageError;
use kernel_storage::plugin_emits::{self, MINUTE_MS, TICK_PASS, TICK_PASSES_MAX};
use kernel_storage::state_log::Clock;
use kernel_storage::state_log::page::{self, PAGE_KINDS_MAX};
use kernel_storage::subscriptions;
use rusqlite::{Connection, ErrorCode, OptionalExtension, Transaction, TransactionBehavior};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

#[cfg(test)]
mod tests;

/// How often the host's prune thread ticks, the minute one plugin's emits are budgeted by.
pub const TICK_EVERY: Duration = Duration::from_millis(MINUTE_MS);

/// The refusal of a store read or write the prune could not finish.
const STORE: &str = "host_prune_store";

/// One subscription a plugin holds: the stem it reads and the bare kinds of that stem it
/// takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub plugin: &'static str,
    pub stem: &'static str,
    pub kinds: Vec<&'static str>,
}

/// What one prune tick did: the passes it ran and the bodies they tombstoned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ticked {
    pub passes: usize,
    pub tombstoned: u64,
}

/// A store failure with a fixed code, so no SQLite text leaves the prune. Output: the
/// refusal.
fn refused() -> StorageError {
    StorageError(STORE.to_owned())
}

/// The subscriptions a grant table holds: per grant that subscribes, one per stem in the
/// order its entries first name the stem, the bare kinds in entry order. Input: the table.
/// Output: them.
///
/// # Panics
///
/// When an entry is not `<stem>.<Kind>`, when a grant names more than [`PAGE_KINDS_MAX`]
/// kinds of one stem, or when a plugin holds one stem twice.
pub fn held(table: &[BundledGrant]) -> Vec<Held> {
    let mut built: Vec<Held> = Vec::new();
    for grant in table.iter().filter(|grant| !grant.subscribes.is_empty()) {
        for entry in grant.subscribes {
            let (stem, kind) = entry
                .split_once('.')
                .expect("a granted subscription is <stem>.<Kind>");
            match built
                .iter_mut()
                .find(|held| held.plugin == grant.plugin && held.stem == stem)
            {
                Some(held) => held.kinds.push(kind),
                None => built.push(Held {
                    plugin: grant.plugin,
                    stem,
                    kinds: vec![kind],
                }),
            }
        }
    }
    for held in &built {
        assert!(
            held.kinds.len() <= PAGE_KINDS_MAX,
            "one subscription names at most {PAGE_KINDS_MAX} kinds"
        );
    }
    built
}

/// The bundled plugins' subscriptions, built once. Output: them.
pub fn bundled_held() -> &'static [Held] {
    static HELD: OnceLock<Vec<Held>> = OnceLock::new();
    HELD.get_or_init(|| held(&BUNDLED_GRANTS))
}

/// The prune floor of the bundled plugins, for a [`crate::sdk_emit::Floor`]. Input: the
/// request's transaction. Output: the floor, or the store's refusal.
pub fn bundled_floor(tx: &Transaction<'_>) -> Result<Option<u64>, StorageError> {
    floor(tx, bundled_grants(), bundled_held())
}

/// The prune floor: the seq before the oldest record any subscription has not yet received,
/// none when no subscription has one pending. A subscription whose plugin may no longer read
/// its stem, or that has no cursor yet, holds nothing back. Each cursor costs one indexed
/// read of one seq per kind. Inputs: the store, the grants and the subscriptions. Output:
/// the floor, or the store's refusal.
pub fn floor(
    db: &Connection,
    grants: &Grants,
    subscriptions: &[Held],
) -> Result<Option<u64>, StorageError> {
    let mut floor: Option<u64> = None;
    for held in subscriptions {
        if !grants.reads_events(held.plugin, held.stem) {
            continue;
        }
        let Some(cursor) = subscriptions::read(db, held.plugin, held.stem)? else {
            continue;
        };
        let Some(provider) = grants.provider_of(held.stem) else {
            continue;
        };
        let after = i64::try_from(cursor.seq).map_err(|_| refused())?;
        let mut statement = db.prepare_cached(page::PAGE_SQL).map_err(|_| refused())?;
        for kind in &held.kinds {
            let stored = format!("plugin.{provider}.{kind}");
            let pending: Option<i64> = statement
                .query_row(rusqlite::params![stored, after, 1], |row| row.get(0))
                .optional()
                .map_err(|_| refused())?;
            let Some(pending) = pending.and_then(|seq| u64::try_from(seq).ok()) else {
                continue;
            };
            let below = pending - 1;
            floor = Some(floor.map_or(below, |floor| floor.min(below)));
        }
    }
    Ok(floor)
}

/// Whether the store holds the log table yet. Input: the connection. Output: the answer, or
/// the store's refusal.
fn logged(db: &Connection) -> Result<bool, StorageError> {
    db.prepare_cached("SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'state_log'")
        .and_then(|mut statement| statement.query_row([], |_| Ok(())).optional())
        .map(|found| found.is_some())
        .map_err(|_| refused())
}

/// One prune tick off the emit path: up to [`TICK_PASSES_MAX`] passes of [`TICK_PASS`], each
/// in its own immediate transaction and another only while the last was capped, under the
/// floor; then one settle, which also clears a checkpoint an emit's prune left owed. It
/// reads first and writes nothing while no pass has work. A store another writer holds past
/// the connection's busy wait ends the tick without an error, and the next tick runs it.
/// Inputs: the store, the time, the grants and the subscriptions. Output: what it did, or
/// the store's refusal.
pub fn tick(
    db: &mut Connection,
    now_ms: u64,
    grants: &Grants,
    subscriptions: &[Held],
) -> Result<Ticked, StorageError> {
    let mut ticked = Ticked::default();
    if !logged(db)? {
        return Ok(ticked);
    }
    let days = plugin_emits::keep_days(db)?;
    while ticked.passes < TICK_PASSES_MAX {
        let below = floor(db, grants, subscriptions)?;
        if !plugin_emits::pending(db, now_ms, days, below)? {
            break;
        }
        let tx = match db.transaction_with_behavior(TransactionBehavior::Immediate) {
            Ok(tx) => tx,
            Err(failure) if failure.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => break,
            Err(_) => return Err(refused()),
        };
        let pass = plugin_emits::prune(&tx, now_ms, days, below, TICK_PASS)?;
        tx.commit().map_err(|_| refused())?;
        ticked.passes += 1;
        ticked.tombstoned += pass.tombstoned;
        if !pass.capped {
            break;
        }
    }
    plugin_emits::settle(db)?;
    Ok(ticked)
}

/// Ticks once, then again after each wait that says to go on. Inputs: the store, the grants,
/// the subscriptions, the clock in milliseconds, the wait (true to tick again, false to end)
/// and the sink of each tick's result. Output: none.
pub fn run(
    db: &mut Connection,
    grants: &Grants,
    subscriptions: &[Held],
    now: impl Fn() -> u64,
    mut wait: impl FnMut() -> bool,
    mut report: impl FnMut(&Result<Ticked, StorageError>),
) {
    loop {
        report(&tick(db, now(), grants, subscriptions));
        if !wait() {
            return;
        }
    }
}

/// Starts the host's prune thread: a tick now and one every [`TICK_EVERY`] until the host
/// stops, each failure printed as one `host_prune_failed` line. Inputs: the store's writer
/// and the flag. Output: the thread, or the OS's refusal to start it.
pub fn spawn(mut db: Connection, serving: Arc<Serving>) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("host-prune".to_owned())
        .spawn(move || {
            run(
                &mut db,
                bundled_grants(),
                bundled_held(),
                || Clock::System.now_ms(),
                || serving.wait(TICK_EVERY),
                |result| {
                    if let Err(error) = result {
                        eprintln!("host_prune_failed {}", error.0);
                    }
                },
            );
        })
}
