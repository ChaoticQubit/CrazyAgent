use std::collections::BTreeSet;
use std::sync::{Arc, PoisonError, RwLock};

use bus_gateway::Switches;
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use kernel_plugin_host::registry;
use rusqlite::Connection;

#[cfg(test)]
mod tests;

/// The owner's plugin switches as the host's own store holds them: the bundled plugins the
/// owner turned off, read from `app_plugin_state` rows keyed `code:<plugin id>`. A plugin
/// with no row is on. A row under a bare plugin id, as the 2.4.4 tables kept them, is never
/// read. A set that could not be read answers every plugin off, as the gateway asks of a
/// source that cannot tell. Every clone shares one set, which [`Self::switched`] replaces.
#[derive(Debug, Clone)]
pub struct HostSwitches {
    off: Arc<RwLock<Option<BTreeSet<String>>>>,
}

impl HostSwitches {
    /// Reads the off set from the host's store. Input: a connection to it. Output: the
    /// switches; when the table cannot be read, switches that answer every plugin off.
    #[must_use]
    pub fn load(db: &Connection) -> Self {
        match registry::off_code_plugins(db) {
            Ok(off) => Self::from_off(off),
            Err(_) => Self {
                off: Arc::default(),
            },
        }
    }

    /// Takes in one committed switch for every clone: reads the off set again, and when it
    /// cannot be read keeps the set held with this one change. A set never read stays unread.
    /// Inputs: a connection that sees the committed switches, the plugin switched and whether
    /// it is on now.
    pub fn switched(&self, db: &Connection, plugin: &str, on: bool) {
        let read = registry::off_code_plugins(db);
        let mut held = self.off.write().unwrap_or_else(PoisonError::into_inner);
        match (read, held.as_mut()) {
            (Ok(next), _) => *held = Some(next),
            (Err(_), Some(off)) if on => {
                off.remove(plugin);
            }
            (Err(_), Some(off)) => {
                off.insert(plugin.to_owned());
            }
            (Err(_), None) => {}
        }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Option<BTreeSet<String>>> {
        self.off.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Builds switches from a read off set.
    ///
    /// # Panics
    ///
    /// When a name is not a bundled plugin id: the read keeps only those.
    fn from_off(off: BTreeSet<String>) -> Self {
        for name in &off {
            assert!(
                BUNDLED_GRANTS.iter().any(|grant| grant.plugin == name),
                "an off switch names only a bundled plugin"
            );
        }
        Self {
            off: Arc::new(RwLock::new(Some(off))),
        }
    }
}

impl Switches for HostSwitches {
    fn is_on(&self, plugin: &str) -> bool {
        match &*self.read() {
            Some(off) => !off.contains(plugin),
            None => false,
        }
    }
}
