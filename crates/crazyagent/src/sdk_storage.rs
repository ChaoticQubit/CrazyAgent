use kernel_plugin_host::permission::{BundledGrant, ENGINE_PLUGIN_KINDS, Permission, Tier};
use kernel_storage::StorageError;
use kernel_storage::namespace::{self, Namespace};
use kernel_storage::state_log::KIND_BYTES_MAX;
use kernel_storage::state_log::page::{self, PAGE_EVENTS_MAX, PAGE_KINDS_MAX};
use rusqlite::Transaction;
use sdk::Refusal;
use sdk::generated::{events, storage};

use crate::engine::EngineError;
use crate::sdk_emit::TxLog;
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

/// The start of every stored kind a plugin's served capability emits: `plugin.<id>.<Kind>`.
const STORED_KIND_PREFIX: &str = "plugin.";

/// The codes of the namespace's bounds, which a plugin's own input caused.
const REJECTED_CODES: [&str; 3] = [
    "namespace_key_bounds",
    "namespace_value_bounds",
    "namespace_full",
];

/// The engine's provider of `storage.*` and `events.read` inside one owner request. A
/// plugin reaches only its own namespace and its own served event kinds, both named by the
/// caller id the bus sets, never by an input. Writes append through the request's one log,
/// the same one its plugin emits use, so they commit or roll back with the request at one
/// revision; an entry that lends none is read-only.
pub struct StorageProvider<'t, 'a, 'c> {
    tx: &'t Transaction<'c>,
    log: Option<&'t TxLog<'a, 'c>>,
    at_ms: u64,
    grants: &'t [BundledGrant],
    permissions: &'t [Permission],
}

impl<'t, 'a, 'c> StorageProvider<'t, 'a, 'c> {
    /// A provider that reads only: puts and removes are refused `storage_read_only`.
    /// Inputs: the request's transaction, the bundled grants and the capability facts.
    /// Output: the provider.
    pub fn reading(
        tx: &'t Transaction<'c>,
        grants: &'t [BundledGrant],
        permissions: &'t [Permission],
    ) -> Self {
        Self {
            tx,
            log: None,
            at_ms: 0,
            grants,
            permissions,
        }
    }

    /// A provider that writes through the request's one log. Inputs: the request's
    /// transaction, its log, the time its events carry, the bundled grants and the
    /// capability facts. Output: the provider.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the first engine entry that lends a log calls it")
    )]
    pub(crate) fn writing(
        tx: &'t Transaction<'c>,
        log: &'t TxLog<'a, 'c>,
        at_ms: u64,
        grants: &'t [BundledGrant],
        permissions: &'t [Permission],
    ) -> Self {
        assert!(
            std::ptr::eq(log.tx(), tx),
            "the log writes in the provider's transaction"
        );
        Self {
            tx,
            log: Some(log),
            at_ms,
            grants,
            permissions,
        }
    }

    /// The request's log, or `storage_read_only` when the entry lent none. Output: it.
    fn log(&self) -> Result<&'t TxLog<'a, 'c>, Refusal> {
        self.log.ok_or_else(|| Refusal::Rejected {
            code: "storage_read_only".to_owned(),
        })
    }

    /// The kinds the caller's served stems declare, without the engine's own kinds and any
    /// whose stored form would pass the log's kind bound. Input: the caller. Output: them.
    fn own_kinds(&self, caller: &str) -> BTreeSet<&'static str> {
        let stems: Vec<&str> = self
            .grants
            .iter()
            .filter(|grant| grant.plugin == caller)
            .flat_map(|grant| grant.capabilities.iter().copied())
            .collect();
        self.permissions
            .iter()
            .filter(|fact| fact.tier != Tier::Kernel)
            .filter(|fact| {
                fact.name
                    .split_once('.')
                    .is_some_and(|(stem, _)| stems.contains(&stem))
            })
            .flat_map(|fact| fact.emits.iter().copied())
            .filter(|kind| !ENGINE_PLUGIN_KINDS.contains(kind))
            .filter(|kind| stored_kind(caller, kind).len() <= KIND_BYTES_MAX)
            .collect()
    }
}

/// The kind a served emit of `plugin` is stored under. Inputs: the plugin id and the kind
/// its capability declares. Output: `plugin.<id>.<Kind>`.
pub(crate) fn stored_kind(plugin: &str, kind: &str) -> String {
    format!("{STORED_KIND_PREFIX}{plugin}.{kind}")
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

/// Carries a store refusal through the log's engine error, code unchanged. Input: the
/// refusal. Output: the engine error.
fn engine(error: StorageError) -> EngineError {
    EngineError(error.0)
}

/// Maps a refusal of a write through the log to the plugin's, as [`refusal`] does: the log's
/// own refusals (read transaction, poisoned log, fence) are `Failed`. Input: the engine
/// error. Output: the SDK refusal.
fn logged(error: EngineError) -> Refusal {
    refusal(StorageError(error.0))
}

/// The namespace of the calling plugin. Input: the caller id the bus set. Output: it.
fn own(caller: &str) -> Result<Namespace, Refusal> {
    Namespace::for_plugin(caller).map_err(refusal)
}

impl storage::Provide for StorageProvider<'_, '_, '_> {
    fn get(&self, caller: &'static str, key: String) -> Result<Option<Vec<u8>>, Refusal> {
        namespace::get(self.tx, &own(caller)?, &key).map_err(refusal)
    }

    fn put(&self, caller: &'static str, key: String, value: Vec<u8>) -> Result<(), Refusal> {
        let log = self.log()?;
        let ns = own(caller)?;
        let put = log.with(|appender| {
            namespace::put(appender, &ns, &key, &value, self.at_ms).map_err(engine)
        });
        put.map_err(logged)
    }

    fn remove(&self, caller: &'static str, key: String) -> Result<bool, Refusal> {
        let log = self.log()?;
        let ns = own(caller)?;
        let removed =
            log.with(|appender| namespace::delete(appender, &ns, &key, self.at_ms).map_err(engine));
        removed.map_err(logged)
    }

    fn keys(
        &self,
        caller: &'static str,
        after: Option<String>,
    ) -> Result<storage::KeyPage, Refusal> {
        let ns = own(caller)?;
        let mut keys = namespace::list(self.tx, &ns, after.as_deref(), sdk::LIST_ITEMS_MAX + 1)
            .map_err(refusal)?;
        let more = keys.len() > sdk::LIST_ITEMS_MAX;
        keys.truncate(sdk::LIST_ITEMS_MAX);
        Ok(storage::KeyPage { keys, more })
    }
}

impl events::Provide for StorageProvider<'_, '_, '_> {
    fn read(
        &self,
        caller: &'static str,
        after: u64,
        kinds: Vec<String>,
    ) -> Result<events::EventPage, Refusal> {
        let own = self.own_kinds(caller);
        let not_own = || Refusal::Rejected {
            code: "events_kind_not_own".to_owned(),
        };
        let wanted: BTreeSet<&str> = match kinds.is_empty() {
            true => own.iter().copied().collect(),
            false => kinds.iter().map(String::as_str).collect(),
        };
        if !wanted.iter().all(|kind| own.contains(kind)) {
            return Err(not_own());
        }
        if wanted.len() > PAGE_KINDS_MAX {
            return Err(Refusal::Rejected {
                code: "events_kinds_too_many".to_owned(),
            });
        }
        let stored: Vec<String> = wanted
            .iter()
            .map(|kind| stored_kind(caller, kind))
            .collect();
        let names: Vec<&str> = stored.iter().map(String::as_str).collect();
        let page = page::read(self.tx, &names, after).map_err(refusal)?;
        let prefix = stored_kind(caller, "");
        let mut events = Vec::with_capacity(page.events.len());
        for event in page.events {
            let kind = event
                .kind
                .strip_prefix(prefix.as_str())
                .filter(|kind| wanted.contains(kind))
                .expect("the page holds only the asked stored kinds");
            events.push(events::LoggedEvent {
                seq: event.seq,
                kind: kind.to_owned(),
                at_ms: event.at_ms,
                body: event.body,
            });
        }
        assert!(events.len() <= PAGE_EVENTS_MAX);
        Ok(events::EventPage {
            events,
            next: page.next,
            more: page.more,
        })
    }
}
